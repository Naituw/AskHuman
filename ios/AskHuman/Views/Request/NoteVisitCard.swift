import SwiftUI
import AHCore
import AHProtocol

extension InboxItem {
    var noteIsSending: Bool {
        if case .sending = state { return true }
        return false
    }

    var noteMode: NoteReplyMode { noteReplyRejection?.mode ?? view?.ask?.noteReplyMode ?? .off }

    var noteTime: String {
        createdAt.formatted(date: Calendar.current.isDateInToday(createdAt) ? .omitted : .abbreviated, time: .shortened)
    }
}

/// The same keyed view holds the editor when a single note gains or loses siblings.
struct NoteVisitCard: View {
    let item: InboxItem
    let ask: AskView
    let composer: AnswerComposer
    let host: AnnotationHost
    let grouped: Bool
    let escalated: Bool
    let expanded: Bool
    let allowsWeb: Bool
    let ended: Bool
    let pageBusy: Bool
    let failure: String?
    /// The failed envelope belongs to a cancellation, which More retries: sending the live page again would answer it.
    let cancelFailed: Bool
    let focus: Binding<Int?>
    let receive: () -> Void
    let settled: () -> Void

    @Environment(AppStore.self) private var store
    @State private var inputReveal = InputRevealTarget()
    @State private var dropHighlight = DropHighlightState()

    private var busy: Bool { pageBusy || item.noteIsSending || composer.isSending }
    private var canAcceptAttachments: Bool { item.noteMode != .off && !busy && !ended }

    private var attachmentIntake: AttachmentIntake {
        AttachmentIntake(
            state: composer.attachmentPreparation(for: 0),
            remaining: { Wire.maxReplyAttachments - composer.attachmentCount },
            isEnabled: { canAcceptAttachments },
            preparationChanged: { id, active in composer.setAttachmentPreparation(id, active: active) },
            onBeforeImport: {
                if grouped && !expanded {
                    store.openNoteSlot(item.id)
                }
            }
        ) { name, mime, data, isImage in
            try composer.addAttachment(name: name, mime: mime, data: data, isImage: isImage, question: 0)
        }
    }

    private var attachmentBridge: CaretAttachmentBridge {
        CaretAttachmentBridge(
            intake: attachmentIntake,
            highlight: dropHighlight,
            limitReachedMessage: BackendError.invalid("At most \(Wire.maxReplyAttachments) attachments per reply.").userMessage
        )
    }
    var body: some View {
        VStack(alignment: .leading, spacing: grouped ? 6 : 16) {
            if grouped { header }
            if escalated, !ended { EscalationNotice(item: item) }
            MessageCard(
                ask: ask, macId: item.macId,
                notes: item.noteMode != .off && store.noteAllowsAnnotations(item) && !busy && !ended
                    ? MessageNotes(composer: composer, host: host) : nil,
                inlineAssets: item.view?.inlineAssets ?? [],
                showsNoteChip: !grouped, allowsWeb: allowsWeb, onSettled: settled
            )
            .endedDimming(ended)

            if !grouped || expanded {
                VStack(alignment: .leading, spacing: 12) {
                    ReplyEditor(
                        composer: composer, index: 0, placeholder: String(localized: "Reply to this note"),
                        focus: focus, inputReveal: inputReveal,
                        groupedReply: grouped,
                        attachmentBridge: attachmentBridge
                    )
                    .disabled(item.noteMode == .off || busy || ended)
                    if showUnavailable { unavailable }
                }
                .card()
                .endedDimming(ended)
            } else {
                if hasReply { bubble } else { quiet }
                if showUnavailable { unavailable }
            }
            if let failure {
                Text(verbatim: failure).font(.footnote).foregroundStyle(.red)
            }
            if grouped, case .failed = item.state, item.noteReplyRejection == nil, !cancelFailed {
                FailedSubmissionNotice(item: item)
                    .disabled(pageBusy)
            }
        }
        .overlay { AttachmentDropHighlight(active: dropHighlight.isTargeted, cornerRadius: 16) }
        .attachmentDropSurface(intake: attachmentIntake, highlight: dropHighlight, zone: "note-card")
        .onChange(of: item.noteMode) { _, mode in
            if mode == .off { host.editing = nil }
        }
    }

    private var hasReply: Bool {
        !composer.answers[0].text.isEmpty || !composer.answers[0].attachments.isEmpty
    }

    private var showUnavailable: Bool {
        if item.noteReplyRejection == .unavailable { return true }
        guard grouped else { return false }
        let action = composer.noteAction(mode: item.noteMode, allowsAnnotations: store.noteAllowsAnnotations(item))
        return action == .received && composer.noteAction(mode: .interject, allowsAnnotations: true) != .received
    }

    private var unavailable: some View {
        Text("This note cannot receive a reply right now.").font(.footnote).foregroundStyle(.secondary)
    }

    private var header: some View {
        HStack {
            ask.noteChip
            Text(verbatim: item.noteTime).font(.caption).foregroundStyle(.secondary)
                .accessibilityIdentifier("note-card-time-\(item.requestId)")
            Spacer()
        }
        .overlay(alignment: .trailing) {
            if item.state == .pending, !ended, !busy, !composer.hasContent, !composer.isPreparingAttachments {
                Button(action: receive) {
                    Image(systemName: "checkmark").font(.subheadline.weight(.semibold))
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain).foregroundStyle(.secondary)
                .accessibilityLabel(Text("note.received"))
                .accessibilityIdentifier("note-card-received-\(item.requestId)")
            }
        }
    }

    private var quiet: some View {
        Button { focus.wrappedValue = 0 } label: {
            Label("Reply to this note", systemImage: "arrow.turn.down.left")
                .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain).font(.subheadline).foregroundStyle(.secondary)
        .disabled(item.noteMode == .off || busy || ended)
        .accessibilityValue(Text("Collapsed"))
        .accessibilityIdentifier("note-slot-\(item.requestId)")
    }

    private var bubble: some View {
        HStack(spacing: 8) {
            Button { focus.wrappedValue = 0 } label: {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: composer.answers[0].text.isEmpty ? "paperclip" : "arrow.turn.down.left")
                        .foregroundStyle(Color.accentColor)
                    if composer.answers[0].text.isEmpty {
                        Text("\(composer.attachmentCount) attachments")
                    } else {
                        Text(verbatim: composer.answers[0].text).lineLimit(3)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }
            .disabled(item.noteMode == .off)
            .accessibilityValue(Text("Collapsed"))
            .accessibilityIdentifier("note-bubble-\(item.requestId)")
            Button { store.clearNoteReply(item) } label: {
                Image(systemName: "xmark").foregroundStyle(.secondary).frame(width: 44, height: 44)
            }
            .accessibilityLabel(Text("Clear"))
            .accessibilityIdentifier("note-bubble-clear-\(item.requestId)")
        }
        .buttonStyle(.plain).font(.subheadline)
        .padding(.leading, 12)
        .background(Color.accentColor.opacity(0.05), in: RoundedRectangle(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color.accentColor.opacity(0.4), style: StrokeStyle(lineWidth: 1, dash: [4, 3])).allowsHitTesting(false) }
        .disabled(busy || ended)
    }
}
