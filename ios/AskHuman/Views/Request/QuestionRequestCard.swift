import SwiftUI
import AHCore
import AHProtocol

/// The message and answer fields of one question request.
struct QuestionRequestCard: View {
    let item: InboxItem
    let ask: AskView
    let composer: AnswerComposer
    let picker: RequestTodoPicker?
    let grouped: Bool
    let failure: String?
    let allowsWeb: Bool
    let escalated: Bool
    let ended: Bool
    let disabled: Bool
    let landing: Landing
    let focus: Binding<Int?>
    let inputTarget: (Int) -> InputRevealTarget
    let annotations: AnnotationHost
    let onSettled: () -> Void
    @Environment(AppStore.self) private var store

    private var allowsAttachmentAnnotations: Bool {
        store.allowsAttachmentAnnotations(item)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if grouped {
                HStack {
                    Chip(text: "Question", systemImage: "questionmark.bubble", tint: .accentColor)
                    Text(verbatim: item.noteTime).font(.caption).foregroundStyle(.secondary)
                        .accessibilityIdentifier("question-card-time-\(item.requestId)")
                    Spacer()
                }
            }
            if case .failed = item.state { FailedSubmissionNotice(item: item) }
            if let failure { Text(verbatim: failure).font(.footnote).foregroundStyle(.red) }
            if escalated, !ended { EscalationNotice(item: item) }
            if !grouped { RequestHeader(item: item) }
            MessageCard(
                ask: ask, macId: item.macId,
                notes: ask.annotatable ? MessageNotes(composer: composer, host: annotations) : nil,
                inlineAssets: item.view?.inlineAssets ?? [],
                allowsWeb: allowsWeb,
                allowsAttachmentAnnotations: allowsAttachmentAnnotations,
                onSettled: onSettled
            )
            .endedDimming(ended)
            VStack(spacing: 0) {
                questions
            }
            .endedDimming(ended)
        }
    }

    @ViewBuilder
    private var questions: some View {
        ForEach(Array(ask.questions.enumerated()), id: \.offset) { index, question in
            QuestionCard(
                index: index, count: ask.questions.count, ask: ask, question: question, composer: composer,
                landing: landing, focus: focus, inputReveal: inputTarget(index), picker: picker,
                allowsAttachmentAnnotations: allowsAttachmentAnnotations
            )
            .background(FrameReader(.card(index)))
            .disabled(disabled)
            // "Next" scrolls to the gap as well so the card does not end flush with the bar.
            .padding(.bottom, 16)
            .background(RequestReadingAnchor(owner: item.id, name: Self.cardID(index)))
            .id(Self.cardID(index))
        }
        if let picker, let state = picker.cardState {
            TodoPickCard(picker: picker, state: state)
                .disabled(disabled)
                .padding(.bottom, 16)
        }
    }

    static func cardID(_ index: Int) -> String { "question-\(index)" }
}

private struct QuestionCard: View {
    let index: Int
    let count: Int
    let ask: AskView
    let question: QuestionView
    let composer: AnswerComposer
    let landing: Landing
    var focus: Binding<Int?>
    let inputReveal: InputRevealTarget
    /// What's next and the Stop confirmation list the project's whole queue through it (D29, docs/specs/todo-list-actions.md);
    /// other asks have a card of their own.
    var picker: RequestTodoPicker?
    var allowsAttachmentAnnotations = false

    @Environment(\.isEnabled) private var isEnabled
    @State private var dropHighlight = DropHighlightState()

    private var attachmentIntake: AttachmentIntake {
        AttachmentIntake(
            state: composer.attachmentPreparation(for: index),
            remaining: { Wire.maxReplyAttachments - composer.attachmentCount },
            isEnabled: { isEnabled && !composer.selectOnly && !composer.isSending },
            preparationChanged: { id, active in composer.setAttachmentPreparation(id, active: active) }
        ) { name, mime, data, isImage in
            try composer.addAttachment(name: name, mime: mime, data: data, isImage: isImage, question: index)
        }
    }

    private var attachmentBridge: CaretAttachmentBridge {
        CaretAttachmentBridge(
            intake: attachmentIntake,
            highlight: dropHighlight,
            limitReachedMessage: BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per reply.").userMessage
        )
    }

    /// The picker that lists the queue in place of the todos the question carries, when this is What's next or the
    /// Stop confirmation and the Mac can give the queue.
    private var queue: RequestTodoPicker? {
        guard ask.listsTodoQueue, let picker, picker.listsQueue else { return nil }
        return picker
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            // A request that is only this question has it in the message area, above (`AskView.isDirectAsk`): the card
            // has the options and the input.
            if !ask.isDirectAsk {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    if count > 1 {
                        Text("\(index + 1)")
                            .font(.footnote.weight(.bold))
                            .foregroundStyle(.white)
                            .frame(width: 22, height: 22)
                            .background(composer.isAnswered(index) ? Color.green : Color.accentColor, in: Circle())
                            .accessibilityLabel("Question \(index + 1) of \(count)")
                    }
                    Group {
                        if ask.isMarkdown {
                            MarkdownView(text: question.text, baseFont: .body.weight(.semibold))
                        } else {
                            FindableText(text: question.text).font(.body.weight(.semibold))
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            if !question.options.isEmpty {
                let listing = self.queue
                // The queue stands where the question's own todos are. With none it stands before the fixed choices that
                // follow it: "end" for What's next, "continue" and "end" for the Stop confirmation.
                let fixed = ask.whatsNext ? 1 : 2
                let slot = listing == nil ? nil : (question.options.firstIndex { $0.todo } ?? max(question.options.count - fixed, 0))
                VStack(spacing: 8) {
                    ForEach(Array(question.options.enumerated()), id: \.offset) { optionIndex, option in
                        if let listing, optionIndex == slot, listing.isVisible {
                            TodoQueueRows(picker: listing)
                        }
                        if listing == nil || !option.todo {
                            OptionRow(
                                option: option, listsTodoQueue: ask.listsTodoQueue, single: composer.single,
                                selected: composer.isSelected(question: index, option: optionIndex)
                            ) {
                                composer.toggle(question: index, option: optionIndex)
                            }
                            .accessibilityIdentifier("option-\(index)-\(optionIndex)")
                        }
                    }
                }
            }
            if !composer.selectOnly {
                ReplyEditor(
                    composer: composer, index: index,
                    placeholder: question.options.isEmpty ? String(localized: "Your answer") : String(localized: "Add a note (optional)"),
                    focus: focus, inputReveal: inputReveal,
                    allowsAttachmentAnnotations: allowsAttachmentAnnotations,
                    attachmentBridge: attachmentBridge
                )
            }
        }
        .card()
        .overlay { AttachmentDropHighlight(active: dropHighlight.isTargeted, cornerRadius: 16) }
        .overlay { LandingFlash(token: landing.question == index ? landing.token : nil) }
        .attachmentDropSurface(intake: attachmentIntake, highlight: dropHighlight, zone: "question-card")
    }
}

/// The flash of a card that "Next" has led to (the popup's `flashCard`): an accent wash that fades.
private struct LandingFlash: View {
    /// Changes every time the card is to flash; `nil` for a card that is not the one led to.
    let token: Int?
    @State private var strength = 0.0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        RoundedRectangle(cornerRadius: 16, style: .continuous)
            .fill(Color.accentColor.opacity(0.14))
            .opacity(strength)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
            .task(id: token) {
                guard token != nil, !reduceMotion else { return }
                // Lights up as the scroll arrives, then fades.
                try? await Task.sleep(for: .milliseconds(180))
                guard !Task.isCancelled else { return }
                withTransaction(Transaction(animation: nil)) { strength = 1 }
                try? await Task.sleep(for: .milliseconds(40))
                guard !Task.isCancelled else { return }
                withAnimation(.easeOut(duration: 0.9)) { strength = 0 }
            }
    }
}
