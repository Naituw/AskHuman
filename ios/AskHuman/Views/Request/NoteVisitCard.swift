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
    let expanded: Bool
    let allowsWeb: Bool
    let ended: Bool
    let pageBusy: Bool
    @Binding var focusedCard: String?
    let receive: () -> Void
    let settled: () -> Void

    @Environment(AppStore.self) private var store
    @State private var inputReveal = InputRevealTarget()

    private var busy: Bool { pageBusy || item.noteIsSending || composer.isSending }
    private var focus: Binding<Int?> {
        Binding(get: { focusedCard == item.id ? 0 : nil }, set: { value in
            if value != nil {
                focusedCard = item.id
                // Even an empty, focused singleton must keep its slot if a sibling arrives.
                if store.noteVisit?.key != nil { store.openNoteSlot(item.id) }
            } else if focusedCard == item.id {
                focusedCard = nil
            }
        })
    }

    var body: some View {
        VStack(alignment: .leading, spacing: grouped ? 6 : 16) {
            if grouped { header }
            MessageCard(
                ask: ask, macId: item.macId,
                notes: item.noteMode != .off && store.noteAllowsAnnotations(item) && !busy && !ended
                    ? MessageNotes(composer: composer, host: host) : nil,
                showsNoteChip: !grouped, allowsWeb: allowsWeb, onSettled: settled
            )
            .endedDimming(ended)

            if !grouped || expanded {
                VStack(alignment: .leading, spacing: 12) {
                    ReplyEditor(
                        composer: composer, index: 0, placeholder: String(localized: "Reply to this note"),
                        focus: focus, inputReveal: inputReveal,
                        onFinish: finishAction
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
            if grouped, case .failed = item.state, item.noteReplyRejection == nil {
                FailedSubmissionNotice(item: item)
                    .disabled(pageBusy)
            }
        }
        .background { if grouped { RequestReadingAnchor(name: item.id) } }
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
            Chip(text: "Note", systemImage: "envelope", tint: NoteAppearance.ink)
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

    private func open() {
        store.openNoteSlot(item.id)
        focusedCard = item.id
    }

    /// Only a card of a group has a "Done" for its reply (a single note's reply is sent with the page's button).
    private var finishAction: (() -> Void)? {
        guard grouped else { return nil }
        return { finishReply() }
    }

    private func finishReply() {
        store.collapseNoteSlot()
        focusedCard = nil
    }

    private var quiet: some View {
        Button(action: open) {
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
            Button(action: open) {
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
