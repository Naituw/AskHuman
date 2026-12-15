import Foundation
import Observation
import AHProtocol
import AHStore

/// The state of the answer form of one question request: selections, free text and reply
/// attachments of every question, with the rules of the Mac popup (`selectOnly`, `single`) and
/// automatic draft saving.
@MainActor
@Observable
public final class AnswerComposer {
    public let key: String
    public let ask: AskView
    public private(set) var answers: [DraftAnswer]
    /// Ids of the project todos picked to go with the answer (docs/specs/special-replies.md D28): the Mac puts
    /// their text into the answer and takes them off the queue. In the order the picker lists them.
    public private(set) var todoIds: [String]
    /// Notes written on passages of the message (docs/specs/message-annotations.md), in reading order: the notes
    /// whose passage the page can show by their position in the message, then the ones it could not find (N3).
    /// They can be sent on their own, including on a mixed page, without filling any individual question.
    public private(set) var annotations: [DraftAnnotation]
    /// Notes and visual marks on attachments or reply images (docs/specs/attachment-annotations.md).
    public private(set) var attachmentAnnotations: [AttachmentAnnotationGroup]
    /// Per-target undo snapshots for image marks (in-memory only).
    @ObservationIgnored private var imageUndoStacks: [String: [[ImageMark]]] = [:]
    /// Notes the message page could not find in the message as it is drawn now: the text changed since the note
    /// was written. Not saved, the page finds out again each time it draws.
    public private(set) var unlocatedAnnotations: Set<Int> = []
    /// What the user chose from the bar menu to go with the answer (away mode on, stop using AskHuman): armed
    /// until the answer is sent or the user takes it back. Not part of the draft: it is a decision of the moment,
    /// and a draft that comes back later should not turn it on by itself.
    public var directive: AnswerDirectiveChoice?
    /// Upload progress while sending (0…1), `nil` otherwise.
    public var uploadProgress: Double?
    /// UIKit's live marked range is part of the open reply, even before its text reaches the draft.
    public var replyHasMarkedText = false
    public var isSending = false
    /// Most recently edited question (option toggled, text changed, attachment added/removed, or
    /// todo picked) and a monotonic counter so repeated edits on the same question still refresh
    /// the navigation anchor after scrolling away.
    public private(set) var lastEditedQuestion: Int?
    public private(set) var editSerial = 0
    private var attachmentPreparations: Set<UUID> = []
    private var preparationStates: [Int: AttachmentPreparationState] = [:]
    public var isPreparingAttachments: Bool { !attachmentPreparations.isEmpty }

    public func attachmentPreparation(for question: Int) -> AttachmentPreparationState {
        if let state = preparationStates[question] { return state }
        let state = AttachmentPreparationState()
        preparationStates[question] = state
        return state
    }

    public func setAttachmentPreparation(_ id: UUID, active: Bool) {
        if active { attachmentPreparations.insert(id) } else { attachmentPreparations.remove(id) }
    }

    @ObservationIgnored private let drafts: DraftStore
    @ObservationIgnored private var saveTask: Task<Void, Never>?
    @ObservationIgnored private let debounce: Duration
    /// Never goes back down while the form lives, so that a late report of the page about a note that is gone
    /// cannot land on a new note that took its number.
    @ObservationIgnored private var nextAnnotationId: Int

    public init(key: String, ask: AskView, drafts: DraftStore, debounce: Duration = .milliseconds(300)) {
        self.key = key
        self.ask = ask
        self.drafts = drafts
        self.debounce = debounce
        let draft = drafts.draft(key: key)
        let stored = draft?.answers ?? []
        // A single-choice live queue (older Macs' What's next, every Stop confirmation) takes one task.
        todoIds = ask.selectOnly ? [] : Array((draft?.todoIds ?? []).prefix(ask.listsTodoQueue && ask.single ? 1 : Wire.maxPickedTodos))
        // Notes belong to a request that offered them: the Mac would drop them from any other.
        let restored = ask.annotatable || ask.isNote ? Self.restoredAnnotations(draft?.annotations ?? []) : []
        annotations = restored
        attachmentAnnotations = ask.annotatable || ask.isNote ? (draft?.attachmentAnnotations ?? []) : []
        nextAnnotationId = (restored.map(\.id).max() ?? 0) + 1
        answers = ask.questions.indices.map { index in
            guard index < stored.count else { return DraftAnswer() }
            var answer = stored[index]
            // The content may have changed since the draft was written: drop what no longer exists.
            let optionCount = ask.questions[index].options.count
            answer.selected = answer.selected.filter { $0 >= 0 && $0 < optionCount }
            if ask.single, answer.selected.count > 1 { answer.selected = Array(answer.selected.prefix(1)) }
            if ask.isNote {
                answer.selected = []
            } else if ask.selectOnly {
                answer.text = ""
                answer.attachments = []
            }
            return answer
        }
        if ask.listsTodoQueue, !answers.isEmpty {
            if ask.single, !todoIds.isEmpty { answers[0].selected = [] }
            else if let end = queueEndOption, !todoIds.isEmpty || answers[0].selected.count > 1 {
                answers[0].selected.removeAll { $0 == end }
            }
        }
    }

    // MARK: rules

    public var selectOnly: Bool { ask.selectOnly && !ask.isNote }
    public var single: Bool { ask.single }
    /// The option that ends the conversation in a request that lists the project's live todo queue (the last one, when it
    /// is not a todo): What's next's "end" and a Stop confirmation's "end conversation".
    private var queueEndOption: Int? {
        guard ask.listsTodoQueue, let options = ask.questions.first?.options,
              let last = options.indices.last, !options[last].todo else { return nil }
        return last
    }
    public var questionCount: Int { ask.questions.count }

    /// A question counts as answered when something was selected, written or attached. The picked todos go
    /// into the last question's answer, so they answer it.
    public func isAnswered(_ question: Int) -> Bool {
        guard answers.indices.contains(question) else { return false }
        if question == questionCount - 1, !todoIds.isEmpty { return true }
        return !answers[question].isEmpty
    }

    public var answeredQuestions: Set<Int> { Set(answers.indices.filter(isAnswered)) }

    public var answeredCount: Int { answers.indices.filter(isAnswered).count }

    /// Whether a question is a bare input: the form takes free text and the question offers no options,
    /// so typing is all there is to do in it. (With options, the text is a note beside a choice.)
    public func isTextOnly(_ question: Int) -> Bool {
        guard !selectOnly, ask.questions.indices.contains(question) else { return false }
        return ask.questions[question].options.isEmpty
    }

    /// Select-only requests need a selection for every question; others may be sent as they are.
    public var canSend: Bool {
        if !readyForSubmission { return false }
        if selectOnly { return answers.allSatisfy { !$0.selected.isEmpty } }
        return true
    }

    var readyForSubmission: Bool { !isSending && !isPreparingAttachments }

    /// Body and attachment annotations on the question card can answer a mixed page without
    /// filling an individual question. Reply attachments count before they have an upload ID.
    func wouldAnswer(_ intent: RequestPageIntent, takesTodos: Bool, takesAttachmentAnnotations: Bool,
                     offersDirectives: Bool) -> Bool {
        if case .preset(let text) = intent { return quickReplies.contains(text) && quickReplyTargets > 0 }
        if intent == .armed { return offersDirectives && directive != nil }
        if !annotations.isEmpty || (takesAttachmentAnnotations && attachmentAnnotationCount > 0) { return true }
        return (takesTodos && !todoIds.isEmpty) || answers.contains {
            !$0.selected.isEmpty || !$0.attachments.isEmpty || !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }

    /// Why the send button is disabled, if it is.
    public var blockedReason: BlockedReason? {
        if selectOnly, !answers.allSatisfy({ !$0.selected.isEmpty }) { return .needsSelection }
        return nil
    }

    public enum BlockedReason: Equatable, Sendable { case needsSelection }

    // MARK: reading progress

    /// Questions whose card bottom has been on screen. As in the Mac popup (spec
    /// `multi-question-vertical.md` V1/V2) the form of several questions cannot be sent before the
    /// last question was seen, so that a stray tap cannot send what was never read.
    ///
    /// This only guards "Send". Where "Next" leads does not depend on it: that follows the position
    /// on screen (`QuestionNavigator`), so a question that was seen but not answered is not skipped.
    public private(set) var seen: Set<Int> = []

    public func markSeen(_ question: Int) {
        // Observation notifies on every write, even of a value already there: scrolling must not.
        guard questionCount > 1, (0..<questionCount).contains(question), !seen.contains(question) else { return }
        seen.insert(question)
    }

    /// A question counts as read once it was seen, or answered (which takes a look at it).
    public func hasRead(_ question: Int) -> Bool {
        seen.contains(question) || isAnswered(question)
    }

    /// Whether the last question was read, which is what lets a form of several questions be sent.
    /// A single question is read the moment the form opens. Once true it stays true, also when the
    /// person scrolls back up.
    public var hasReachedEnd: Bool {
        questionCount <= 1 || hasRead(questionCount - 1)
    }

    /// In a select-only form, the first question that still has no selection: what "Send" is waiting
    /// for. `nil` when the form is complete or takes free text.
    public var firstWithoutSelection: Int? {
        guard selectOnly else { return nil }
        return answers.indices.first { answers[$0].selected.isEmpty }
    }

    /// Whether the form holds anything the user wrote or chose, notes included (they are kept in the draft, N8).
    /// Notes alone do not make a question answered, though: see `isAnswered`.
    public var hasContent: Bool {
        !todoIds.isEmpty || !annotations.isEmpty || !attachmentAnnotations.isEmpty || answers.contains { !$0.isEmpty }
    }

    /// Whether a note's reply editor itself holds text, marked IME text, attachments, or in-flight attachment preparation.
    /// Excludes passage annotations on the message body so an untouched empty reply box still folds when a question joins.
    public var hasActiveNoteReply: Bool {
        replyHasMarkedText
            || isPreparingAttachments
            || (answers.first.map { !$0.text.isEmpty || !$0.attachments.isEmpty } ?? false)
    }

    /// Attachments of the whole form; the Mac accepts a handful per request.
    public var attachmentCount: Int { answers.reduce(0) { $0 + $1.attachments.count } }
    public var canAttachMore: Bool { !selectOnly && attachmentCount < Wire.maxReplyAttachments }

    // MARK: editing

    public func isSelected(question: Int, option: Int) -> Bool {
        guard answers.indices.contains(question) else { return false }
        return answers[question].selected.contains(option)
    }

    public func toggle(question: Int, option: Int) {
        guard answers.indices.contains(question), ask.questions[question].options.indices.contains(option) else { return }
        var selected = answers[question].selected
        if let at = selected.firstIndex(of: option) {
            selected.remove(at: at)
        } else if question == 0, option == queueEndOption {
            selected = [option]
            todoIds = []
        } else if single {
            selected = [option]
        } else {
            selected.append(option)
            selected.sort()
        }
        if ask.listsTodoQueue, !selected.isEmpty {
            if single { todoIds = [] }
            else if let end = queueEndOption, option != end { selected.removeAll { $0 == end } }
        }
        answers[question].selected = selected
        noteEdit(question: question)
        changed()
    }

    // MARK: todos

    public func isTodoPicked(_ id: String) -> Bool { todoIds.contains(id) }

    /// Replaces picked todos in queue order. Picking a task clears the end choice of a live queue (What's next, Stop).
    public func setTodoIds(_ ids: [String]) {
        applyTodoIds(ids, recordEdit: true)
    }

    private func applyTodoIds(_ ids: [String], recordEdit: Bool) {
        guard !selectOnly else { return }
        let ids = Array(ids.prefix(ask.listsTodoQueue && single ? 1 : Wire.maxPickedTodos))
        guard ids != todoIds else { return }
        todoIds = ids
        if ask.listsTodoQueue, !ids.isEmpty, !answers.isEmpty {
            if single { answers[0].selected = [] }
            else if let end = queueEndOption { answers[0].selected.removeAll { $0 == end } }
        }
        if recordEdit, questionCount > 0 {
            noteEdit(question: ask.listsTodoQueue ? 0 : questionCount - 1)
        }
        changed()
    }

    /// Lets go of the picked todos that are no longer in the queue (somebody finished or removed them).
    public func keepTodos(in available: Set<String>) {
        applyTodoIds(todoIds.filter(available.contains), recordEdit: false)
    }

    /// A live queue (What's next, Stop) with the whole queue listed: the options the question carries for queue
    /// entries are not shown any more, so a choice of one of them is let go of (it would be a hidden choice otherwise).
    public func dropTodoOptionSelections() {
        guard ask.listsTodoQueue else { return }
        var dropped = false
        for question in answers.indices {
            let options = ask.questions[question].options
            let kept = answers[question].selected.filter { options.indices.contains($0) && !options[$0].todo }
            if kept != answers[question].selected {
                answers[question].selected = kept
                dropped = true
            }
        }
        if dropped { changed() }
    }

    public func setText(_ text: String, question: Int) {
        guard answers.indices.contains(question), !selectOnly, answers[question].text != text else { return }
        answers[question].text = String(text.prefix(Wire.maxAnswerTextChars))
        noteEdit(question: question)
        changed()
    }

    /// Clears the reply slot of a note. Passage annotations have their own editor.
    public func clearReply() {
        setText("", question: 0)
        for attachment in answers[0].attachments { removeAttachment(id: attachment.id, question: 0) }
    }

    /// Stores the bytes of a new attachment next to the draft and lists it under the question.
    @discardableResult
    public func addAttachment(name: String, mime: String, data: Data, isImage: Bool, question: Int) throws -> DraftAttachment {
        guard answers.indices.contains(question), !selectOnly else { throw BackendError.invalid("This question takes no attachments.") }
        guard data.count <= Wire.maxAssetBytes else { throw BackendError.tooLarge }
        guard attachmentCount < Wire.maxReplyAttachments else {
            throw BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per reply.")
        }
        let id = Bytes.newId()
        let localName = id + "-" + Self.safeFileName(name)
        let directory = drafts.filesDirectory(key: key)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try data.write(to: directory.appendingPathComponent(localName), options: .atomic)
        // One reply: the files of all its questions go out together, so their names are told apart across them.
        let name = AttachmentNames.unique(name, among: answers.flatMap { $0.attachments.map(\.name) })
        let attachment = DraftAttachment(id: id, name: name, mime: mime, size: data.count, isImage: isImage, localName: localName)
        answers[question].attachments.append(attachment)
        noteEdit(question: question)
        changed()
        return attachment
    }

    public func removeAttachment(id: String, question: Int) {
        guard answers.indices.contains(question),
              let at = answers[question].attachments.firstIndex(where: { $0.id == id }) else { return }
        let removed = answers[question].attachments.remove(at: at)
        try? FileManager.default.removeItem(at: url(of: removed))
        // Prune any image marks attached to the removed reply image.
        attachmentAnnotations.removeAll { group in
            if case let .replyImage(qIdx, _, imgId, _, _) = group.target {
                return qIdx == question && imgId == id
            }
            return false
        }
        noteEdit(question: question)
        changed()
    }

    private func noteEdit(question: Int) {
        guard answers.indices.contains(question) else { return }
        lastEditedQuestion = question
        editSerial += 1
    }

    public func url(of attachment: DraftAttachment) -> URL {
        drafts.filesDirectory(key: key).appendingPathComponent(attachment.localName)
    }

    // MARK: notes on the message (docs/specs/message-annotations.md)

    /// Whether the form is full of notes (`Wire.maxAnnotations`).
    public var annotationLimitReached: Bool { annotations.count >= Wire.maxAnnotations }

    /// Whether one more note may be written: the Mac offered notes for this request, and there is room.
    /// Whether the phone can show the message for selecting is for the screen to know.
    public var canAddAnnotation: Bool { (ask.annotatable || ask.isNote) && !annotationLimitReached }

    public func annotation(id: Int) -> DraftAnnotation? { annotations.first { $0.id == id } }

    /// Whether the page found the note's passage when it last drew the message.
    public func isLocated(_ id: Int) -> Bool { !unlocatedAnnotations.contains(id) }

    /// Keeps a note about the passage `start..<end` (offsets into the text of the message page, as the page
    /// reported them), reading order restored. `quote` is the passage as seen. Nothing is added, and `nil` comes
    /// back, when notes are not offered, the form is full, or the passage or the note is empty.
    @discardableResult
    public func addAnnotation(start: Int, end: Int, quote: String, note: String) -> DraftAnnotation? {
        let quote = Self.cleanQuote(quote)
        let note = Self.cleanNote(note)
        guard canAddAnnotation, start >= 0, end > start, !quote.isEmpty, !note.isEmpty else { return nil }
        let added = DraftAnnotation(id: nextAnnotationId, start: start, end: end, quote: quote, note: note)
        nextAnnotationId += 1
        annotations.append(added)
        sortAnnotations()
        changed()
        return added
    }

    /// Replaces what a note says. False when there is no such note or the new text is empty (the note then stays as it
    /// was; taking a note away is `removeAnnotation`).
    @discardableResult
    public func setAnnotationNote(_ note: String, id: Int) -> Bool {
        guard let index = annotations.firstIndex(where: { $0.id == id }) else { return false }
        let note = Self.cleanNote(note)
        guard !note.isEmpty else { return false }
        if annotations[index].note != note {
            annotations[index].note = note
            changed()
        }
        return true
    }

    public func removeAnnotation(id: Int) {
        guard let index = annotations.firstIndex(where: { $0.id == id }) else { return }
        annotations.remove(at: index)
        if unlocatedAnnotations.contains(id) { unlocatedAnnotations.remove(id) }
        changed()
    }

    /// What the message page found for one note when it drew the message.
    public struct AnnotationPosition: Equatable, Sendable {
        public var id: Int
        public var start: Int
        public var end: Int
        /// False when neither the stored offsets nor a search for the quote found the passage.
        public var located: Bool

        public init(id: Int, start: Int, end: Int, located: Bool) {
            self.id = id
            self.start = start
            self.end = end
            self.located = located
        }
    }

    /// Takes what the page reports after drawing the message: the offsets a note really sits at now (kept in the
    /// draft, so that the next drawing starts from them) and which notes it could not find. Reading order is
    /// restored, the notes without a place last (N3). Reports about notes that are gone are ignored; nothing is
    /// written, or saved, when nothing changed, because the page reports after every drawing.
    public func applyAnnotationPositions(_ reports: [AnnotationPosition]) {
        var moved = false
        var lost = unlocatedAnnotations
        for report in reports {
            guard let index = annotations.firstIndex(where: { $0.id == report.id }) else { continue }
            guard report.located else {
                lost.insert(report.id)
                continue
            }
            lost.remove(report.id)
            guard report.start >= 0, report.end > report.start,
                  annotations[index].start != report.start || annotations[index].end != report.end else { continue }
            annotations[index].start = report.start
            annotations[index].end = report.end
            moved = true
        }
        if lost != unlocatedAnnotations { unlocatedAnnotations = lost }
        if sortAnnotations() || moved { changed() }
    }

    /// The notes as the wire carries them, in reading order.
    public var annotationItems: [AnnotationItem] {
        annotations.map { AnnotationItem(quote: $0.quote, note: $0.note) }
    }

    // MARK: attachment & image annotations (docs/specs/attachment-annotations.md)

    /// Total attachment text notes + image marks across all targets.
    public var attachmentAnnotationCount: Int {
        attachmentAnnotations.reduce(0) { $0 + $1.itemCount }
    }

    /// Combined message + attachment/image annotation count.
    public var totalAnnotationCount: Int {
        annotations.count + attachmentAnnotationCount
    }

    public func annotationCount(forAsset assetId: String) -> Int {
        attachmentAnnotations.reduce(0) { acc, group in
            if case let .attachment(_, _, aid, _) = group.target, aid == assetId {
                return acc + group.itemCount
            }
            return acc
        }
    }

    public func annotationCount(forReplyAttachment attachmentId: String) -> Int {
        attachmentAnnotations.reduce(0) { acc, group in
            if case let .replyImage(_, _, imgId, _, _) = group.target, imgId == attachmentId {
                return acc + group.itemCount
            }
            return acc
        }
    }

    public func imageMarks(for target: AttachmentAnnotationTarget) -> [ImageMark] {
        let key = target.stableKey
        for group in attachmentAnnotations {
            if case let .image(t, marks, _, _, _, _, _, _) = group, t.stableKey == key {
                return marks
            }
        }
        return []
    }

    public func textAnnotations(forAsset assetId: String, viewMode: TextAnnotationViewMode? = nil) -> [TextAttachmentEntry] {
        for group in attachmentAnnotations {
            if case let .text(target, entries) = group,
               case let .attachment(_, _, aid, _) = target, aid == assetId {
                guard let viewMode else { return entries }
                return entries.filter { ($0.viewMode ?? .rendered) == viewMode }
            }
        }
        return []
    }

    public func canAddAttachmentAnnotation(for target: AttachmentAnnotationTarget) -> Bool {
        guard ask.annotatable || ask.isNote else { return false }
        guard totalAnnotationCount < Wire.maxTotalAnnotations else { return false }
        let key = target.stableKey
        let existing = attachmentAnnotations.first(where: { $0.target.stableKey == key })?.itemCount ?? 0
        return existing < Wire.maxAttachmentAnnotationsPerTarget
    }

    public func canUndoImageMark(for target: AttachmentAnnotationTarget) -> Bool {
        !(imageUndoStacks[target.stableKey]?.isEmpty ?? true)
    }

    @discardableResult
    public func addImageMark(
        for target: AttachmentAnnotationTarget, geometry: ImageMarkGeometry, note: String? = nil
    ) -> ImageMark? {
        guard canAddAttachmentAnnotation(for: target), Self.isValidGeometry(geometry) else { return nil }
        let key = target.stableKey
        let cleanedNote = note.map(Self.cleanNote).flatMap { $0.isEmpty ? nil : $0 }
        if let idx = attachmentAnnotations.firstIndex(where: {
            if case .image = $0 { return $0.target.stableKey == key }
            return false
        }), case let .image(existingTarget, existingMarks, _, _, _, _, _, _) = attachmentAnnotations[idx] {
            pushUndo(existingMarks, forKey: key)
            let mark = ImageMark(number: existingMarks.count + 1, geometry: geometry, note: cleanedNote)
            attachmentAnnotations[idx] = .image(target: existingTarget, marks: existingMarks + [mark])
            changed()
            return mark
        }
        pushUndo([], forKey: key)
        let mark = ImageMark(number: 1, geometry: geometry, note: cleanedNote)
        attachmentAnnotations.append(.image(target: target, marks: [mark]))
        changed()
        return mark
    }

    public func updateImageMarkNote(for target: AttachmentAnnotationTarget, number: Int, note: String?) {
        let key = target.stableKey
        guard let idx = attachmentAnnotations.firstIndex(where: {
            if case .image = $0 { return $0.target.stableKey == key }
            return false
        }), case .image(let t, var marks, _, _, _, _, _, _) = attachmentAnnotations[idx],
              let mIdx = marks.firstIndex(where: { $0.number == number }) else { return }
        let cleaned = note.map(Self.cleanNote).flatMap { $0.isEmpty ? nil : $0 }
        if marks[mIdx].note != cleaned {
            marks[mIdx].note = cleaned
            attachmentAnnotations[idx] = .image(target: t, marks: marks)
            changed()
        }
    }

    public func updateImageMarkGeometry(for target: AttachmentAnnotationTarget, number: Int, geometry: ImageMarkGeometry) {
        guard Self.isValidGeometry(geometry) else { return }
        let key = target.stableKey
        guard let idx = attachmentAnnotations.firstIndex(where: {
            if case .image = $0 { return $0.target.stableKey == key }
            return false
        }), case .image(let t, var marks, _, _, _, _, _, _) = attachmentAnnotations[idx],
              let mIdx = marks.firstIndex(where: { $0.number == number }) else { return }
        pushUndo(marks, forKey: key)
        marks[mIdx].geometry = geometry
        attachmentAnnotations[idx] = .image(target: t, marks: marks)
        changed()
    }

    public func removeImageMark(for target: AttachmentAnnotationTarget, number: Int) {
        let key = target.stableKey
        guard let idx = attachmentAnnotations.firstIndex(where: {
            if case .image = $0 { return $0.target.stableKey == key }
            return false
        }), case let .image(t, marks, _, _, _, _, _, _) = attachmentAnnotations[idx] else { return }
        let remaining = marks.filter { $0.number != number }
        guard remaining.count != marks.count else { return }
        pushUndo(marks, forKey: key)
        let renumbered = Self.renumber(remaining)
        if renumbered.isEmpty {
            attachmentAnnotations.remove(at: idx)
        } else {
            attachmentAnnotations[idx] = .image(target: t, marks: renumbered)
        }
        changed()
    }

    @discardableResult
    public func undoImageMark(for target: AttachmentAnnotationTarget) -> Bool {
        let key = target.stableKey
        guard var stack = imageUndoStacks[key], let previous = stack.popLast() else { return false }
        imageUndoStacks[key] = stack
        let renumbered = Self.renumber(previous)
        if let idx = attachmentAnnotations.firstIndex(where: {
            if case .image = $0 { return $0.target.stableKey == key }
            return false
        }) {
            if renumbered.isEmpty {
                attachmentAnnotations.remove(at: idx)
            } else {
                attachmentAnnotations[idx] = .image(target: target, marks: renumbered)
            }
        } else if !renumbered.isEmpty {
            attachmentAnnotations.append(.image(target: target, marks: renumbered))
        }
        changed()
        return true
    }

    @discardableResult
    public func addTextAttachmentAnnotation(
        assetId: String, name: String, viewMode: TextAnnotationViewMode, quote: String, note: String,
        heading: String? = nil, lineStart: Int? = nil, lineEnd: Int? = nil, start: Int? = nil, end: Int? = nil
    ) -> Bool {
        let target = AttachmentAnnotationTarget.attachment(assetId: assetId, name: name)
        let cleanQ = Self.cleanQuote(quote)
        let cleanN = Self.cleanNote(note)
        guard canAddAttachmentAnnotation(for: target), !cleanQ.isEmpty, !cleanN.isEmpty else { return false }
        let entry = TextAttachmentEntry(
            quote: cleanQ, note: cleanN, viewMode: viewMode,
            lineStart: lineStart, lineEnd: lineEnd, heading: heading, start: start, end: end
        )
        let key = target.stableKey
        if let idx = attachmentAnnotations.firstIndex(where: {
            if case .text = $0 { return $0.target.stableKey == key }
            return false
        }), case let .text(existingTarget, existingEntries) = attachmentAnnotations[idx] {
            attachmentAnnotations[idx] = .text(target: existingTarget, entries: existingEntries + [entry])
        } else {
            attachmentAnnotations.append(.text(target: target, entries: [entry]))
        }
        changed()
        return true
    }

    @discardableResult
    public func updateTextAttachmentAnnotation(assetId: String, entryIndex: Int, note: String) -> Bool {
        let key = AttachmentAnnotationTarget.attachment(assetId: assetId).stableKey
        let cleanN = Self.cleanNote(note)
        guard !cleanN.isEmpty,
              let idx = attachmentAnnotations.firstIndex(where: {
                  if case .text = $0 { return $0.target.stableKey == key }
                  return false
              }),
              case .text(let target, var entries) = attachmentAnnotations[idx],
              entries.indices.contains(entryIndex) else { return false }
        entries[entryIndex].note = cleanN
        attachmentAnnotations[idx] = .text(target: target, entries: entries)
        changed()
        return true
    }

    public func removeTextAttachmentAnnotation(assetId: String, entryIndex: Int) {
        let key = AttachmentAnnotationTarget.attachment(assetId: assetId).stableKey
        guard let idx = attachmentAnnotations.firstIndex(where: {
            if case .text = $0 { return $0.target.stableKey == key }
            return false
        }), case .text(let target, var entries) = attachmentAnnotations[idx],
              entries.indices.contains(entryIndex) else { return }
        entries.remove(at: entryIndex)
        if entries.isEmpty {
            attachmentAnnotations.remove(at: idx)
        } else {
            attachmentAnnotations[idx] = .text(target: target, entries: entries)
        }
        changed()
    }

    public func htmlAnnotations(for target: AttachmentAnnotationTarget) -> [HtmlAnnotationEntry] {
        let key = target.stableKey
        for group in attachmentAnnotations {
            if case let .html(t, _, entries) = group, t.stableKey == key { return entries }
        }
        return []
    }

    public func htmlAnnotationCount(for target: AttachmentAnnotationTarget) -> Int {
        htmlAnnotations(for: target).count
    }

    @discardableResult
    public func addHtmlAnnotation(
        for target: AttachmentAnnotationTarget,
        payload: HtmlAnnotationKind,
        viewport: HtmlViewport? = nil,
        note: String? = nil
    ) -> HtmlAnnotationEntry? {
        guard canAddAttachmentAnnotation(for: target) else { return nil }
        let cleanedNote = note.map { Self.cleanNote($0) }.flatMap { $0.isEmpty ? nil : $0 }
        if case .text = payload, cleanedNote == nil { return nil }
        let key = target.stableKey
        if let idx = attachmentAnnotations.firstIndex(where: {
            if case .html = $0 { return $0.target.stableKey == key }
            return false
        }), case let .html(existingTarget, existingViewport, existingEntries) = attachmentAnnotations[idx] {
            let entry = HtmlAnnotationEntry(number: existingEntries.count + 1, payload: payload, note: cleanedNote)
            attachmentAnnotations[idx] = .html(
                target: existingTarget,
                viewport: viewport ?? existingViewport,
                entries: existingEntries + [entry]
            )
            changed()
            return entry
        }
        let entry = HtmlAnnotationEntry(number: 1, payload: payload, note: cleanedNote)
        attachmentAnnotations.append(.html(target: target, viewport: viewport, entries: [entry]))
        changed()
        return entry
    }

    @discardableResult
    public func updateHtmlAnnotationNote(
        for target: AttachmentAnnotationTarget,
        number: Int,
        note: String?
    ) -> Bool {
        let key = target.stableKey
        guard let idx = attachmentAnnotations.firstIndex(where: {
            if case .html = $0 { return $0.target.stableKey == key }
            return false
        }), case .html(let existingTarget, let viewport, var entries) = attachmentAnnotations[idx],
              let entryIdx = entries.firstIndex(where: { $0.number == number }) else { return false }
        let cleanedNote = note.map { Self.cleanNote($0) }.flatMap { $0.isEmpty ? nil : $0 }
        if case .text = entries[entryIdx].payload, cleanedNote == nil { return false }
        entries[entryIdx].note = cleanedNote
        attachmentAnnotations[idx] = .html(target: existingTarget, viewport: viewport, entries: entries)
        changed()
        return true
    }

    public func removeHtmlAnnotation(for target: AttachmentAnnotationTarget, number: Int) {
        let key = target.stableKey
        guard let idx = attachmentAnnotations.firstIndex(where: {
            if case .html = $0 { return $0.target.stableKey == key }
            return false
        }), case let .html(existingTarget, viewport, entries) = attachmentAnnotations[idx] else { return }
        let remaining = entries.filter { $0.number != number }
        if remaining.isEmpty {
            attachmentAnnotations.remove(at: idx)
        } else {
            attachmentAnnotations[idx] = .html(
                target: existingTarget,
                viewport: viewport,
                entries: Self.renumberHtml(remaining)
            )
        }
        changed()
    }

    /// Builds wire `AttachmentAnnotationGroup` payloads, resolving reply-image `imageId` to the
    /// uploaded `uploadId` and question-scoped `imageIndex`.
    public func wireAttachmentAnnotations(uploads: [String: String]) -> [AttachmentAnnotationGroup] {
        attachmentAnnotations.compactMap { group in
            switch group {
            case let .text(target, entries):
                return entries.isEmpty ? nil : .text(target: target, entries: entries)
            case let .image(target, marks, _, _, _, _, _, _):
                guard !marks.isEmpty else { return nil }
                let renumbered = Self.renumber(marks)
                if case let .replyImage(qIdx, _, imageId, uploadId, filename) = target {
                    let resolvedUpload = uploadId ?? imageId.flatMap { uploads[$0] }
                    let resolvedIndex: Int? = {
                        guard answers.indices.contains(qIdx), let imageId else { return nil }
                        let imgOnly = answers[qIdx].attachments.filter(\.isImage)
                        return imgOnly.firstIndex { $0.id == imageId }
                    }()
                    guard resolvedUpload != nil || resolvedIndex != nil else { return nil }
                    let mapped = AttachmentAnnotationTarget.replyImage(
                        questionIndex: qIdx, imageIndex: resolvedIndex, imageId: nil,
                        uploadId: resolvedUpload, filename: filename
                    )
                    return .image(target: mapped, marks: renumbered)
                }
                return .image(target: target, marks: renumbered)
            case let .html(target, viewport, entries):
                guard !entries.isEmpty else { return nil }
                return .html(target: target, viewport: viewport, entries: Self.renumberHtml(entries))
            }
        }
    }

    private func pushUndo(_ marks: [ImageMark], forKey key: String) {
        var stack = imageUndoStacks[key] ?? []
        if stack.count >= 30 { stack.removeFirst() }
        stack.append(marks)
        imageUndoStacks[key] = stack
    }

    private static func renumber(_ marks: [ImageMark]) -> [ImageMark] {
        marks.enumerated().map { idx, m in
            ImageMark(number: idx + 1, geometry: m.geometry, note: m.note)
        }
    }

    private static func renumberHtml(_ entries: [HtmlAnnotationEntry]) -> [HtmlAnnotationEntry] {
        entries.enumerated().map { idx, e in
            HtmlAnnotationEntry(number: idx + 1, payload: e.payload, note: e.note)
        }
    }

    private static func isValidGeometry(_ geom: ImageMarkGeometry) -> Bool {
        switch geom {
        case let .box(x, y, w, h):
            return x.isFinite && y.isFinite && w.isFinite && h.isFinite && w > 0.002 && h > 0.002
        case let .arrow(x1, y1, x2, y2):
            return x1.isFinite && y1.isFinite && x2.isFinite && y2.isFinite && hypot(x2 - x1, y2 - y1) > 0.005
        case let .pin(x, y):
            return x.isFinite && y.isFinite
        }
    }

    /// Notes with a place by position, then the ones without (stable: notes at one position keep their order).
    /// True when the order changed.
    @discardableResult
    private func sortAnnotations() -> Bool {
        let ordered = annotations.enumerated().sorted { left, right in
            let leftLost = unlocatedAnnotations.contains(left.element.id)
            let rightLost = unlocatedAnnotations.contains(right.element.id)
            if leftLost != rightLost { return rightLost }
            if !leftLost, left.element.start != right.element.start { return left.element.start < right.element.start }
            return left.offset < right.offset
        }.map(\.element)
        guard ordered != annotations else { return false }
        annotations = ordered
        return true
    }

    /// A draft written for a request is taken back as it is, minus what cannot be right: no more than the limit,
    /// no empty or repeated note, no negative offsets (the page finds a passage by its quote when the offsets
    /// are off).
    private static func restoredAnnotations(_ stored: [DraftAnnotation]) -> [DraftAnnotation] {
        var seen: Set<Int> = []
        var kept: [DraftAnnotation] = []
        for var note in stored {
            note.quote = cleanQuote(note.quote)
            note.note = cleanNote(note.note)
            guard !note.quote.isEmpty, !note.note.isEmpty, seen.insert(note.id).inserted else { continue }
            note.start = max(0, note.start)
            note.end = max(note.start + 1, note.end)
            kept.append(note)
            if kept.count == Wire.maxAnnotations { break }
        }
        return kept
    }

    /// What the user wrote, without the blanks around it, cut to the limit the Mac keeps.
    private static func cleanNote(_ text: String) -> String {
        String(text.trimmingCharacters(in: .whitespacesAndNewlines).prefix(Wire.maxNoteChars))
    }

    /// A passage on one line (runs of blanks and line breaks become one space), cut in the middle with `…` where it
    /// is longer than the Mac keeps. The page already hands passages over like this; this keeps a wrong one from
    /// reaching the wire.
    private static func cleanQuote(_ text: String) -> String {
        let folded = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let scalars = Array(folded.unicodeScalars)
        guard scalars.count > Wire.maxQuoteChars else { return folded }
        let head = (Wire.maxQuoteChars - 1) / 2
        let tail = Wire.maxQuoteChars - 1 - head
        var cut = String.UnicodeScalarView()
        cut.append(contentsOf: scalars.prefix(head))
        cut.append("…")
        cut.append(contentsOf: scalars.suffix(tail))
        return String(cut)
    }

    // MARK: quick replies

    /// The quick replies the question carries, in the order the menu lists them (docs/specs/special-replies.md D27):
    /// the Mac's own list for this request. None for What's next and a strict choice, where a sentence is no answer.
    public var quickReplies: [String] {
        guard !selectOnly, !ask.whatsNext else { return [] }
        return ask.quickReplies
    }

    /// Whether a quick reply would be this question's answer (D18): the question has nothing in it yet. Picked
    /// project todos go with the last question, so they answer it.
    public func quickReplyFills(_ question: Int) -> Bool {
        answers.indices.contains(question) && !isAnswered(question)
    }

    /// How many questions a click on a quick reply would answer; the menu greys the replies out at 0.
    public var quickReplyTargets: Int {
        quickReplies.isEmpty ? 0 : answers.indices.filter(quickReplyFills).count
    }

    // MARK: sending

    public enum NoteAction: Equatable, Sendable {
        case received, interject, wake
    }

    public func noteAction(mode: NoteReplyMode, allowsAnnotations: Bool) -> NoteAction {
        let reply = answers[0]
        let hasContent = !reply.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !reply.attachments.isEmpty || (allowsAnnotations && !annotations.isEmpty)
        guard hasContent else { return .received }
        switch mode {
        case .off: return .received
        case .interject: return .interject
        case .wake: return .wake
        }
    }

    public func noteSubmission(
        action: NoteAction, uploads: [String: String], allowsAnnotations: Bool
    ) -> (answers: [AnswerItem], annotations: [AnnotationItem], wake: Bool) {
        if action == .received { return ([AnswerItem(q: 0, sel: [0])], [], false) }
        // The question exists on the wire for older phones. A reply never selects its option.
        let content = items(uploads: uploads).filter { $0.text != nil || !$0.images.isEmpty || !$0.files.isEmpty }
        return (content, allowsAnnotations ? annotationItems : [], action == .wake)
    }

    /// The wire answers: one item per answered question, with the upload ids of its attachments. With a quick reply
    /// (D18) every question that has no answer yet gets it as its text; the answered ones stay as they are.
    public func items(uploads: [String: String], fillingWith quickReply: String? = nil) -> [AnswerItem] {
        let reply = quickReply?.trimmingCharacters(in: .whitespacesAndNewlines)
        return answers.indices.compactMap { index in
            // The picked todos travel beside the items (`todoIds`), not as an item of their own.
            guard !answers[index].isEmpty else {
                guard let reply, !reply.isEmpty, quickReplies.contains(quickReply ?? ""), quickReplyFills(index) else { return nil }
                return AnswerItem(q: index, sel: [], text: reply, images: [], files: [])
            }
            let answer = answers[index]
            let text = answer.text.trimmingCharacters(in: .whitespacesAndNewlines)
            var images: [String] = []
            var files: [String] = []
            for attachment in answer.attachments {
                guard let uploadId = uploads[attachment.id] else { continue }
                if attachment.isImage { images.append(uploadId) } else { files.append(uploadId) }
            }
            return AnswerItem(q: index, sel: ask.isNote ? [] : answer.selected.sorted(), text: text.isEmpty ? nil : text, images: images, files: files)
        }
    }

    /// Forgets the draft (the request is finished).
    public func discard() {
        retired = true
        saveTask?.cancel()
        for state in preparationStates.values { state.cancel() }
        drafts.removeInBackground(key: key)
    }

    /// Stops any future draft writes once the request has ended even while its page stays open.
    public func retire() {
        retired = true
        saveTask?.cancel()
    }

    // MARK: saving

    private var retired = false

    private func changed() {
        guard !retired else { return }
        saveTask?.cancel()
        let snapshot = Draft(
            answers: answers, todoIds: todoIds, annotations: annotations,
            attachmentAnnotations: attachmentAnnotations
        )
        let drafts = drafts
        let key = key
        let debounce = debounce
        // Keep debounce cancellation and submission serialized on @MainActor so an older debounced
        // snapshot can never overtake `flush()` or `discard()`, while disk I/O runs on `ioQueue`.
        saveTask = Task {
            try? await Task.sleep(for: debounce)
            guard !Task.isCancelled, !retired else { return }
            drafts.saveInBackground(snapshot, key: key)
        }
    }

    /// Writes the draft right now (the form is leaving the screen).
    public func flush() {
        guard !retired else { return }
        saveTask?.cancel()
        drafts.saveInBackground(
            Draft(
                answers: answers, todoIds: todoIds, annotations: annotations,
                attachmentAnnotations: attachmentAnnotations
            ),
            key: key
        )
    }

    private static func safeFileName(_ name: String) -> String {
        let cleaned = name.map { "/\\:".contains($0) ? "_" : $0 }
        let text = String(cleaned).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? "file" : String(text.suffix(80))
    }
}
