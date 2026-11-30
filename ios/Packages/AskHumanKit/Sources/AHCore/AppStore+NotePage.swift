import Foundation

public enum NotePageSendResult: Equatable, Sendable {
    case finished, needsWake, paused
    case stopped(id: String, reason: String)
}

/// An event can arrive during the upload or before submitAnswer returns. Keep the first result
/// even when the send loop has not yet installed its continuation.
@MainActor
final class NoteMemberWaiter {
    let id: String
    let macId: String
    private var result: NotePageSendResult?
    private var continuation: CheckedContinuation<NotePageSendResult, Never>?

    init(_ item: InboxItem) {
        id = item.id
        macId = item.macId
    }

    var isResolved: Bool { result != nil }

    func resolve(_ result: NotePageSendResult) {
        guard self.result == nil else { return }
        self.result = result
        continuation?.resume(returning: result)
        continuation = nil
    }

    func value() async -> NotePageSendResult {
        if let result { return result }
        return await withCheckedContinuation { continuation = $0 }
    }
}

extension AppStore {
    public var notePagePlan: NotePagePlan { planNotes(noteVisit?.members ?? []) }

    private func planNotes(_ members: [InboxItem]) -> NotePagePlan {
        NotePagePlan(members: members, composer: composer(for:), allowsAnnotations: noteAllowsAnnotations)
    }

    /// A swipe authorizes acknowledgements for exactly the group the person saw.
    @discardableResult
    public func receiveAll(_ row: NoteGroupRow) async -> NotePageSendResult {
        guard let key = NoteGroupKey(row.anchor) else { return .paused }
        let items = state.inbox.filter { NoteGroupKey($0) == key }
        let ids = row.members.map(\.id)
        guard let live = projectNoteGroups(items, hasDraft: hasDraft(for:)).rowByMemberID[row.id],
              live.members.map(\.id) == ids, canReceiveAll(live) else { return .paused }
        return await sendNoteBatch(ids, wakeConsented: false, receivedOnly: true)
    }

    public func sendNotePage(wakeConsented: Bool) async -> NotePageSendResult {
        await sendNoteBatch(noteVisit?.members.map(\.id) ?? [], wakeConsented: wakeConsented)
    }

    /// Sends this list of requests even if the reader switches detail or started from an inbox row.
    public func sendNoteBatch(_ ids: [String], wakeConsented: Bool) async -> NotePageSendResult {
        await sendNoteBatch(ids, wakeConsented: wakeConsented, receivedOnly: false)
    }

    private func sendNoteBatch(_ ids: [String], wakeConsented: Bool, receivedOnly: Bool) async -> NotePageSendResult {
        guard !notePageBusy else { return .paused }
        let plan = planNotes(ids.compactMap(item(id:)))
        guard !plan.steps.isEmpty else { return .finished }
        if plan.needsWakeConsent && !wakeConsented { return .needsWake }
        guard !plan.isPreparingAttachments, state.foreground else { return .paused }

        noteBatchBackgrounded = false
        let task = Task { await sendPlannedNotes(plan.steps, wakeConsented: wakeConsented, receivedOnly: receivedOnly) }
        notePageTask = task
        defer { notePageTask = nil }
        return await task.value
    }

    private func sendPlannedNotes(_ steps: [NotePagePlan.Step], wakeConsented: Bool, receivedOnly: Bool) async -> NotePageSendResult {
        for step in steps {
            guard let item = item(id: step.id), let form = composer(for: item) else { continue }
            // While an earlier acknowledgement was in flight the reader may have started a reply.
            if receivedOnly {
                let idle = item.state == .pending || item.noteReplyRejection != nil
                if !idle || form.hasContent || form.isSending || form.isPreparingAttachments || form.uploadProgress != nil {
                    return .paused
                }
            }
            let current = planNotes([item])
            guard let action = current.steps.first?.action else { continue }
            guard state.foreground, !noteBatchBackgrounded, !current.isPreparingAttachments else { return .paused }
            if action == .wake && !wakeConsented { return .needsWake }
            // A Mac may stop taking replies while earlier cards are sending. Acknowledge only an
            // empty card; keep an unsendable reply for the person who wrote it.
            if action == .received, form.noteAction(mode: .interject, allowsAnnotations: true) != .received {
                return .stopped(id: item.id, reason: NoteReplyRejection.unavailable.rawValue)
            }

            let result = await sendNoteMember(item, form: form, action: action)
            if result != .finished { return result }
        }
        return .finished
    }

    private func sendNoteMember(
        _ item: InboxItem, form: AnswerComposer, action: AnswerComposer.NoteAction
    ) async -> NotePageSendResult {
        let waiter = NoteMemberWaiter(item)
        noteMemberWaiter = waiter
        defer { noteMemberWaiter = nil }
        do {
            try await send(form, item: item, noteAction: action)
        } catch {
            // The engine may have finished this request while its snapshot and event are still
            // on their way to the store. Its history distinguishes that from a failed upload.
            if error as? BackendError == .unknownRequest, await backend.history().contains(where: { $0.id == item.id }) {
                waiter.resolve(.finished)
            } else if !waiter.isResolved {
                let pageID = noteVisit.flatMap { $0.contains(item.id) ? $0.id : nil } ?? item.id
                reportRequestError(describeError?(error) ?? error.localizedDescription, for: pageID)
                waiter.resolve(.stopped(id: item.id, reason: error.localizedDescription))
            }
        }
        return await waiter.value()
    }
}
