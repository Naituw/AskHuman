import SwiftUI
import AHCore
import AHProtocol

/// A confirmation (permission prompt, stop hook): title, context, detail and the buttons the Mac offers.
struct ConfirmScreen: View {
    let item: InboxItem
    /// The earlier exchanges of this session above the form, when the page offers them.
    var history: RequestHistory?
    @Environment(AppStore.self) private var store
    @State private var detailReady = false

    private var sending: Bool { if case .sending = item.state { true } else { false } }

    var body: some View {
        if let confirm = item.view?.confirm, let composer = store.confirmComposer(for: item) {
            // Set once the request has ended somewhere else while the page is open (§3.7): a strip says so, the
            // body fades and nothing takes an answer.
            let finished = store.endedNotice(for: item.id)
            let ended = finished != nil
            ScrollView {
                VStack(spacing: 0) {
                    if let history { SessionThreadView(history: history) }
                    VStack(alignment: .leading, spacing: 16) {
                        if case .failed = item.state { FailedSubmissionNotice(item: item) }
                        RequestHeader(item: item)
                        DetailCard(confirm: confirm, item: item, onSettled: { detailReady = true })
                            .background(RequestReadingAnchor(name: "confirmation-detail"))
                            .endedDimming(ended)
                        VStack(spacing: 10) {
                            ForEach(confirm.choices, id: \.wireIndex) { choice in
                                ChoiceRow(choice: choice, selected: composer.selectedWireIndex == choice.wireIndex) {
                                    composer.select(wireIndex: choice.wireIndex)
                                }
                                .accessibilityIdentifier("choice-\(choice.wireIndex)")
                            }
                        }
                        .background(RequestReadingAnchor(name: "confirmation-choices"))
                        // Disabled plain buttons are paler by themselves: no `endedDimming` on top.
                        .disabled(composer.isSending || sending || ended)
                        if let field = composer.visibleInput {
                            InputCard(field: field, composer: composer)
                                .background(RequestReadingAnchor(name: "confirmation-input"))
                                .disabled(composer.isSending || sending || ended)
                                .endedDimming(ended)
                        }
                        // Its countdown means nothing once the request has ended.
                        if !ended { ExpiryLabel(date: composer.expiresAt) }
                    }
                    .readableWidth()
                    .pageMargins()
                    .padding(.vertical)
                    // Floating action bar keeps zero top padding so `safeAreaBar` does not steal taps above Submit.
                    .padding(.bottom, BottomBar.floats ? 10 : 0)
                    .background(RequestReadingAnchor(name: "request-top"))
                    .background(RequestScrollPosition(id: item.id, store: store, ready: detailReady || confirm.detail.trimmedBody.isEmpty, intent: history?.thread.intent ?? 0))
                    .requestRoom(history)
                }
                .background(InboxDropTarget(.page))
                .background { if let history { ThreadScrollHook(history: history) } }
            }
            .background(Color(.systemGroupedBackground))
            .overlay(alignment: .bottom) { if let history { SessionReturnCapsule(history: history) } }
            .scrollDismissesKeyboard(.interactively)
            .actionBar {
                bar(composer: composer, confirm: confirm)
            }
            .endedStrip(finished, id: item.id)
            .endedCue(finished)
        }
    }

    private func bar(composer: ConfirmComposer, confirm: ConfirmView) -> some View {
        let sending: Bool = { if case .sending = item.state { return true } else { return false } }()
        let ended = store.endedNotice(for: item.id) != nil
        let connection = store.requestConnection(macId: item.macId)
        return GlassGroup(spacing: 4) {
            VStack(spacing: BottomBar.floats ? 8 : 6) {
                if ended {
                    Text("This request has ended.").font(.caption).foregroundStyle(.secondary).barStatusChip(compact: true)
                } else if let notice = connection.notice(
                    offlineText: "The device is offline. Try again when it is back.", removable: store.canRemoveForNow(item)
                ) {
                    let line = HStack(spacing: 3) {
                        if notice.progressing { ProgressView().controlSize(.mini) }
                        Text(notice.text).accessibilityIdentifier("request-connection")
                        if let action = notice.action { NoticeActionWords(action: action) }
                    }
                    .font(.caption).foregroundStyle(notice.color)
                    if notice.action != nil {
                        // The whole chip is the button (its glass is around the button: see `barChipButtonLabel()`).
                        Button { store.removalPrompt = item.id } label: { line.barChipButtonLabel() }
                            .buttonStyle(.plain)
                            .barChipButtonGlass()
                            .accessibilityIdentifier("hint-remove")
                    } else {
                        line.barStatusChip(compact: true)
                    }
                } else if sending {
                    Text("Waiting for the origin device to confirm…").font(.caption).foregroundStyle(.secondary).barStatusChip(compact: true)
                }
                Button {
                    Task {
                        do {
                            try await store.decide(composer, item: item)
                        } catch {
                            store.reportRequestError(error.userMessage, for: item.id)
                        }
                    }
                } label: {
                    HStack(spacing: 6) {
                        if composer.isSending || sending { ProgressView().controlSize(.small).tint(.white) }
                        Text(confirm.submitLabel.isEmpty ? String(localized: "Submit") : confirm.submitLabel).font(.headline)
                    }
                    .frame(maxWidth: .infinity)
                }
                .barPrimaryButton()
                .disabled(!composer.canSubmit || ended || connection != .ready || sending)
                .accessibilityIdentifier("submit-button")
            }
        }
        .pageMargins()
        // Keep zero top padding on floating bars so `safeAreaBar` does not steal taps above Submit.
        .padding(.top, BottomBar.floats ? 0 : 10)
        .padding(.bottom, 10)
        .classicBarBacking()
    }
}

private struct DetailCard: View {
    let confirm: ConfirmView
    let item: InboxItem
    var onSettled: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            FindableText(text: confirm.title).font(.title3.weight(.semibold))
            if !confirm.context.isEmpty {
                Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 6) {
                    ForEach(confirm.context, id: \.id) { field in
                        GridRow {
                            Text(field.label).font(.footnote).foregroundStyle(.secondary).gridColumnAlignment(.trailing)
                            value(of: field)
                        }
                    }
                }
            }
            let summary = confirm.detail.distinctSummary
            let body = confirm.detail.trimmedBody
            if summary != nil || !body.isEmpty {
                Divider()
                if let summary {
                    VStack(alignment: .leading, spacing: 4) {
                        Text("Reason")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        FindableText(text: summary)
                            .font(.body)
                            .textSelection(.enabled)
                    }
                }
                if !body.isEmpty {
                    WebMarkdownView(text: body, onSettled: onSettled)
                        .inlineFiles(macId: item.macId, refs: item.view?.inlineAssets ?? [])
                }
            }
        }
        .card()
    }

    @ViewBuilder
    private func value(of field: ConfirmFieldView) -> some View {
        switch field.kind {
        case "path":
            FindableText(text: field.value)
                .font(.system(.footnote, design: .monospaced))
                .lineLimit(2)
                .truncationMode(.middle)
                .textSelection(.enabled)
        case "timestamp":
            if let ms = Double(field.value) {
                Text(Date(timeIntervalSince1970: ms / 1000), format: .dateTime.month().day().hour().minute().second())
                    .font(.footnote)
            } else {
                FindableText(text: field.value).font(.footnote)
            }
        default:
            FindableText(text: field.value).font(.footnote).textSelection(.enabled)
        }
    }
}

private struct ChoiceRow: View {
    let choice: ConfirmChoiceView
    let selected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                    .font(.title3)
                    .foregroundStyle(selected ? tint : Color(.tertiaryLabel))
                VStack(alignment: .leading, spacing: 3) {
                    FindableText(text: choice.label).font(.body.weight(.semibold)).foregroundStyle(.primary)
                    if !choice.description.isEmpty {
                        FindableText(text: choice.description).font(.footnote).foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if choice.recommended {
                    Chip(text: "Recommended", systemImage: "star.fill", tint: .orange)
                }
            }
            .padding(14)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(selected ? tint.opacity(0.12) : Color(.secondarySystemGroupedBackground)))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(selected ? tint : .clear, lineWidth: 1.5))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var tint: Color {
        switch choice.role {
        case "destructive", "danger": .red
        case "primary": .accentColor
        default: .gray
        }
    }
}

private struct InputCard: View {
    let field: ConfirmInputView
    let composer: ConfirmComposer

    var body: some View {
        @Bindable var composer = composer
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(verbatim: field.label).font(.subheadline.weight(.semibold))
                if field.required { Text("Required").font(.caption).foregroundStyle(.red) }
                Spacer()
                Text("\(composer.input.count)/\(field.maxChars)").font(.caption).foregroundStyle(.tertiary)
            }
            TextField(field.placeholder, text: $composer.input, axis: .vertical)
                .lineLimit(1...8)
                .padding(10)
                .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                .onChange(of: composer.input) { _, value in
                    if value.count > field.maxChars { composer.input = String(value.prefix(field.maxChars)) }
                }
                .accessibilityIdentifier("confirm-input")
        }
        .card()
    }
}

private struct ExpiryLabel: View {
    let date: Date

    var body: some View {
        let remaining = date.timeIntervalSinceNow
        if remaining > 0 {
            HStack(spacing: 6) {
                Image(systemName: "timer")
                if remaining < 3600 {
                    Text("Expires in \(Text(timerInterval: Date.now...date, countsDown: true))")
                } else {
                    Text("Expires in \(Text(date, style: .relative))")
                }
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .center)
        }
    }
}
