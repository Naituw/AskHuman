import AHProtocol

/// Local editing actions take the place of the page's ordinary primary action.
public enum RequestPagePrimaryMode: Equatable {
    case ordinary, finishReply, addTodo
}

/// The bar reads the whole page. Each send step still belongs to a single request.
public struct NotePagePlan: Equatable, Sendable {
    public struct Step: Equatable, Sendable {
        public let id: String
        public let action: AnswerComposer.NoteAction
    }

    public private(set) var steps: [Step] = []
    public private(set) var action: AnswerComposer.NoteAction = .received
    public var isAll: Bool { steps.count > 1 }
    public var needsWakeConsent: Bool { steps.contains { $0.action == .wake } }
    public private(set) var annotationCount = 0
    public private(set) var uploadProgress: Double?
    public private(set) var isPreparingAttachments = false

    @MainActor
    public init(members: [InboxItem], composer: (InboxItem) -> AnswerComposer?, allowsAnnotations: (InboxItem) -> Bool) {
        // The projection orders the whole session, which may include a sibling row with an older wire model.
        for item in members {
            guard let ask = item.view?.ask, ask.isNote, let form = composer(item) else { continue }
            let mode = item.noteReplyRejection?.mode ?? ask.noteReplyMode
            let allowed = mode != .off && allowsAnnotations(item)
            let route = form.noteAction(mode: mode, allowsAnnotations: allowed)
            if allowed { annotationCount += form.annotations.count }
            if form.isPreparingAttachments { isPreparingAttachments = true }
            if form.isSending { uploadProgress = form.uploadProgress }
            // A single note keeps its button title while its submission is in flight.
            if members.count == 1 { action = route }
            if case .sending = item.state { continue }
            guard !form.isSending else { continue }
            steps.append(Step(id: item.id, action: route))
            if route == .wake || action == .received { action = route }
        }
    }
}
