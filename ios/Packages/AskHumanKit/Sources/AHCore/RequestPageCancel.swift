import Foundation

/// Values the confirmation dialog can localize. Only categories with content appear in its counts.
public enum RequestPageDiscardCategory: CaseIterable, Hashable, Sendable {
    case noteReplies, choices, answerText, images, files, savedAnnotations
    case selectedTodos, armedInstruction, instructionNote, addTodoDraft
}

/// A project writer can outlive its request. Its draft is counted under the newest card at confirmation.
struct RequestCardDiscard: Sendable {
    let counts: [RequestPageDiscardCategory: Int]
    let departedWriter: String?
}

public struct RequestPageDiscardSummary: Equatable, Sendable {
    public internal(set) var questionCount = 0
    public internal(set) var noteCount = 0
    public internal(set) var counts: [RequestPageDiscardCategory: Int] = [:]
}

public struct RequestPageCancelResult: Sendable {
    public struct Failure: Equatable, Sendable {
        public let id: String
        public let reason: String
    }

    public let blockedBeforeStart: Bool
    public let failures: [Failure]
    public let survivors: RequestPageBatch?
}

extension AnswerComposer {
    func discardCounts(todoDrafts: Int) -> [RequestPageDiscardCategory: Int] {
        let attachments = answers.flatMap(\.attachments)
        let images = attachments.filter(\.isImage).count
        let counts: [RequestPageDiscardCategory: Int] = [
            ask.isNote ? .noteReplies : .answerText: answers.filter { !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.count,
            .choices: answers.reduce(0) { $0 + $1.selected.count },
            .images: images, .files: attachments.count - images,
            .savedAnnotations: annotations.count, .selectedTodos: todoIds.count,
            .armedInstruction: directive == nil ? 0 : 1,
            .instructionNote: directive?.note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false ? 1 : 0,
            .addTodoDraft: todoDrafts
        ]
        return counts.filter { $0.value > 0 }
    }
}
