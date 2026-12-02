import Foundation
import AHProtocol

public enum NotePageSendResult: Equatable, Sendable {
    case finished, needsWake, paused
    case stopped(id: String, reason: String)
}

public enum RequestPageIntent: Equatable, Sendable {
    case answer, preset(String), armed, retry(clientMsgId: String)
}

/// The cards authorized by one tap, in submission order. A wake confirmation holds this same value.
public struct RequestPageBatch: Sendable {
    let visitID: String?
    let epoch: UInt64
    let noteIDs: [String]
    let questionID: String?
    let intent: RequestPageIntent

    var ids: [String] { noteIDs + (questionID.map { [$0] } ?? []) }
    var isMixed: Bool { questionID != nil }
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
    var submittedQuestion: (summary: RequestSummary, epoch: UInt64)?
    var waiter: PageMemberWaiter?

    init(_ batch: RequestPageBatch) { self.batch = batch }

    func finish(_ id: String, _ end: FinishedRequest) {
        terminalIDs.insert(id)
        if batch.questionID == id { questionFinish = end }
        if let waiter, waiter.item.id == id {
            waiter.resolve(end.outcome == .answered && end.by == nil ? .accepted : .ended)
        }
    }
}

extension AppStore {
    public var notePagePlan: NotePagePlan {
        NotePagePlan(members: noteVisit?.notes ?? [], composer: composer(for:), allowsAnnotations: noteAllowsAnnotations)
    }

    public func captureRequestPage(_ visit: NoteVisit, intent: RequestPageIntent = .answer) -> RequestPageBatch {
        var action = intent
        if intent == .answer, let question = visit.question, composer(for: question)!.directive != nil { action = .armed }
        return RequestPageBatch(visitID: visit.id, epoch: requestNavigationEpoch, noteIDs: visit.notes.map(\.id),
                                questionID: visit.question?.id, intent: action)
    }

    /// A swipe authorizes acknowledgements for exactly the group the person saw.
    @discardableResult
    public func receiveAll(_ row: NoteGroupRow) async -> NotePageSendResult {
        let ids = row.members.map(\.id)
        guard let live = requestPages(state.inbox).rowByMemberID[row.id],
              live.members.map(\.id) == ids, canReceiveAll(live) else { return .paused }
        return await runPage(noteBatch(ids), wakeConsented: false, receivedOnly: true)
    }

    private func noteBatch(_ ids: [String]) -> RequestPageBatch {
        let visitID = noteVisit.flatMap { visit in ids.contains(where: visit.contains) ? visit.id : nil }
        return RequestPageBatch(visitID: visitID, epoch: requestNavigationEpoch, noteIDs: ids, questionID: nil, intent: .answer)
    }

    private enum PageStep {
        case ended, blocked(NotePageSendResult)
        case ready(InboxItem, AnswerComposer, AnswerComposer.NoteAction?)
    }

    private func step(_ id: String, in batch: RequestPageBatch, wakeConsented: Bool) -> PageStep {
        let question = id == batch.questionID
        if pageSubmission?.terminalIDs.contains(id) == true || noteVisit?.terminalIDs.contains(id) == true {
            return question ? .blocked(.paused) : .ended
        }
        guard let item = item(id: id) else {
            return !question && history.contains { $0.id == id } ? .ended : .blocked(.paused)
        }
        if case .sending = item.state { return .blocked(.paused) }
        guard state.requestConnection(macId: item.macId) == .ready, let form = composer(for: item),
              form.canSend, form.uploadProgress == nil else { return .blocked(.paused) }
        if question {
            guard questionAllows(batch.intent, form: form, item: item) else { return .blocked(.paused) }
            return .ready(item, form, nil)
        }
        let action = noteAction(item, form)
        if action == .wake {
            if batch.isMixed { return .blocked(.stopped(id: id, reason: NoteReplyRejection.needsWake.rawValue)) }
            if !wakeConsented { return .blocked(.needsWake) }
        }
        return .ready(item, form, action)
    }

    private func noteAction(_ item: InboxItem, _ form: AnswerComposer) -> AnswerComposer.NoteAction {
        let mode = item.noteReplyRejection?.mode ?? item.view!.ask!.noteReplyMode
        return form.noteAction(mode: mode, allowsAnnotations: noteAllowsAnnotations(item))
    }

    private func questionAllows(_ intent: RequestPageIntent, form: AnswerComposer, item: InboxItem) -> Bool {
        if case .retry(let id) = intent {
            guard case .failed(id, _) = item.state else { return false }
            return true
        }
        guard form.hasReachedEnd, !hasTodoDraft(for: item.id) else { return false }
        let offersMenu = offersDirectives(for: item)
        if case .preset = intent, !offersMenu { return false }
        return form.wouldAnswer(intent, takesTodos: macTakesPickedTodos(item.macId), offersDirectives: offersMenu)
    }

    /// nil enables this page action. A note-only wake confirmation and a blocked card keep their own result.
    public func pageSendBlock(_ batch: RequestPageBatch, wakeConsented: Bool = false) -> NotePageSendResult? {
        guard !notePageBusy, state.foreground, !batch.ids.isEmpty else { return .paused }
        var firstWake: NotePageSendResult?
        for id in batch.ids {
            if case .blocked(let reason) = step(id, in: batch, wakeConsented: wakeConsented) {
                if reason == .paused { return .paused }
                firstWake = firstWake ?? reason
            }
        }
        return firstWake
    }

    public func sendPage(_ batch: RequestPageBatch, wakeConsented: Bool = false) async -> NotePageSendResult {
        await runPage(batch, wakeConsented: wakeConsented, receivedOnly: false)
    }

    private func runPage(_ batch: RequestPageBatch, wakeConsented: Bool, receivedOnly: Bool) async -> NotePageSendResult {
        // Leaving the screen may cancel the caller. The store owns the already authorized operation.
        await Task {
            if let block = pageSendBlock(batch, wakeConsented: wakeConsented) { return block }
            let operation = PageSubmission(batch)
            pageSubmission = operation
            defer { pageSubmission = nil }
            let result = await sendMembers(operation, wakeConsented: wakeConsented, receivedOnly: receivedOnly)
            settleQuestion(operation)
            return result
        }.value
    }

    private func mayContinue(_ operation: PageSubmission) -> Bool {
        if operation.backgrounded { return false }
        guard let id = operation.batch.questionID else { return true }
        return operation.questionFinish == nil && item(id: id) != nil
    }

    private func sendMembers(_ operation: PageSubmission, wakeConsented: Bool, receivedOnly: Bool) async -> NotePageSendResult {
        let batch = operation.batch
        for id in batch.ids {
            guard mayContinue(operation) else { return .paused }
            switch step(id, in: batch, wakeConsented: wakeConsented) {
            case .ended: continue
            case .blocked(let result): return result
            case .ready(let item, let form, let action):
                if receivedOnly, form.hasContent || (item.state != .pending && item.noteReplyRejection == nil) { return .paused }
                if action == .received, form.noteAction(mode: .interject, allowsAnnotations: true) != .received {
                    return .stopped(id: id, reason: NoteReplyRejection.unavailable.rawValue)
                }
                switch await sendMember(item, form: form, action: action, operation: operation) {
                case .blocked(let result): return result
                // An older local envelope can win during this question's upload, before this batch enqueues.
                case .accepted where id == batch.questionID && operation.submittedQuestion == nil: return .paused
                case .ended where id == batch.questionID: return .paused
                case .accepted, .ended: break
                }
            }
        }
        return .finished
    }

    /// Called after an attachment upload, before the next upload or the envelope. This step owns the form's
    /// isSending and uploadProgress. Other cards can finish or change mode on either engine stream meanwhile.
    func canSubmitAfterUpload(_ operation: PageSubmission, item: InboxItem, form: AnswerComposer, action: AnswerComposer.NoteAction?) -> Bool {
        guard mayContinue(operation), let live = self.item(id: item.id), state.requestConnection(macId: item.macId) == .ready else { return false }
        if let action { return !operation.terminalIDs.contains(item.id) && noteAction(live, form) == action }
        return questionAllows(operation.batch.intent, form: form, item: live)
    }

    private func sendMember(
        _ item: InboxItem, form: AnswerComposer, action: AnswerComposer.NoteAction?, operation: PageSubmission
    ) async -> PageMemberResult {
        let batch = operation.batch
        let waiter = PageMemberWaiter(item)
        operation.waiter = waiter
        defer { operation.waiter = nil }
        do {
            if action == nil, case .retry(let message) = batch.intent {
                try await retry(message, item: item, epoch: batch.epoch)
                operation.submittedQuestion = (item.summary, batch.epoch)
            } else {
                let preset: String? = if case .preset(let text) = batch.intent { text } else { nil }
                try await send(form, item: item, quickReply: preset, noteAction: action, epoch: batch.epoch, operation: operation)
            }
        } catch {
            if error as? BackendError == .unknownRequest {
                let ended = await backend.history().contains { $0.id == item.id }
                waiter.resolve(ended ? .ended : .blocked(.paused))
            } else if !waiter.isResolved {
                reportRequestError(describeError?(error) ?? error.localizedDescription, for: batch.visitID ?? item.id)
                waiter.resolve(.blocked(.stopped(id: item.id, reason: error.localizedDescription)))
            }
        }
        return await waiter.value()
    }
}
