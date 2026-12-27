import SwiftUI
import AHCore
import AHProtocol

/// One Agent session: live view, the question it waits on, and a way to talk to it.
struct AgentDetailScreen: View {
    let id: String
    @Environment(AppStore.self) private var store

    var body: some View {
        if let item = store.displayAgent(id: id) {
            AgentDetailContent(item: item, gone: store.agent(id: id) == nil)
        } else {
            ContentUnavailableView("Session not found", systemImage: "questionmark.circle", description: Text("The computer no longer lists this session."))
        }
    }
}

private struct AgentDetailContent: View {
    let item: AgentItem
    /// The Mac no longer lists the session (the page shows its last known state).
    let gone: Bool

    @Environment(AppStore.self) private var store
    @State private var problem: String?
    @State private var notice: String?
    @State private var sentTick = 0

    var body: some View {
        let online = store.isOnline(macId: item.macId)
        let live = online && !gone
        let watch = store.watchState(id: item.id)
        let composer = store.interjectComposer(for: item)
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if !online {
                    Notice(symbol: "desktopcomputer.trianglebadge.exclamationmark", text: "\(item.macName) is not reachable. This is the last state it reported.", tint: .gray)
                } else if gone {
                    Notice(symbol: "tray", text: "The computer no longer lists this session.", tint: .gray)
                }
                AgentHeader(item: item, model: watch?.frame?.model, reasoning: watch?.frame?.reasoning, speed: watch?.frame?.speed)
                if item.view.state == "waiting", let requestId = item.view.waitingRequestId {
                    WaitingCard(item: item) { store.open(macId: item.macId, requestId: requestId) }
                }
                if item.view.pendingInterject > 0 || composer.pendingRecallId != nil || (composer.pendingMessageId != nil && !composer.isSending) {
                    PendingCard(item: item, live: live, composer: composer, onRetry: { send(composer) }) { recalled in
                        guard !recalled.isEmpty else { return }
                        // The recalled text goes in front of what is already being written.
                        composer.text = composer.trimmedText.isEmpty ? recalled : recalled + "\n\n" + composer.text
                    } onProblem: { problem = $0 }
                }
                WatchCard(item: item, watch: watch, live: live)
            }
            .readableWidth()
            .pageMargins()
            .padding(.vertical)
            // Floating bottom bar keeps zero top padding; leave the 8 pt gap at the foot of the scroll content.
            .padding(.bottom, BottomBar.floats ? 16 : 8)
        }
        .background(Color(.systemGroupedBackground))
        .scrollDismissesKeyboard(.interactively)
        .navigationTitle(item.displayTitle)
        .navigationBarTitleDisplayMode(.inline)
        .actionBar {
            bottomBar(live: live, composer: composer)
        }
        .overlay(alignment: .bottom) {
            if let notice {
                Text(notice)
                    .font(.footnote.weight(.medium))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(.thinMaterial, in: Capsule())
                    .padding(.bottom, 90)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                    .accessibilityIdentifier("interject-notice")
            }
        }
        .animation(.snappy, value: notice)
        .onChange(of: store.consumed[item.id]) { _, date in
            guard date != nil else { return }
            show(String(localized: "The Agent read your message."))
        }
        .alert("Could not send", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) {
            if store.needsAgentDeliveryReview(item) {
                Button("I checked the original chat") {
                    store.confirmAgentDeliveryReviewed(item)
                }
            }
            Button("OK", role: .cancel) {}
        } message: {
            Text(problem ?? "")
        }
        .sensoryFeedback(.success, trigger: sentTick)
    }

    private func send(_ composer: InterjectComposer) {
        Task {
            do {
                let outcome = try await store.send(composer, to: item)
                sentTick += 1
                show(outcome.notificationRegistered == false ? String(localized: "Message sent. The notification limit has been reached.") : outcome.status == "delivered" ? String(localized: "Message sent.") : String(localized: "Queued. The Agent reads it at its next step."))
            } catch {
                problem = error.userMessage
            }
        }
    }

    @ViewBuilder
    private func bottomBar(live: Bool, composer: InterjectComposer) -> some View {
        if live, item.view.canInterject.ok {
            InterjectBar(composer: composer) { send(composer) }
        } else {
            let reason = item.view.canInterject.reason ?? (item.isEnded ? "ended" : "notWorking")
            Text(BackendError.rejected(reason).userMessage)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .barStatusChip(compact: true)
                .frame(maxWidth: .infinity)
                .pageMargins()
                .padding(.top, BottomBar.floats ? 0 : 12)
                .padding(.bottom, BottomBar.floats ? 8 : 12)
                .classicBarBacking(hairline: false)
                .accessibilityIdentifier("interject-unavailable")
        }
    }

    private func show(_ text: String) {
        notice = text
        Task {
            try? await Task.sleep(for: .seconds(3))
            if notice == text { notice = nil }
        }
    }
}

// MARK: pieces

private struct Notice: View {
    let symbol: String
    let text: LocalizedStringKey
    let tint: Color

    var body: some View {
        Label {
            Text(text).font(.footnote)
        } icon: {
            Image(systemName: symbol)
        }
        .foregroundStyle(tint == .gray ? Color.secondary : tint)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

private struct AgentHeader: View {
    let item: AgentItem
    /// What the session runs with, as the Mac reported it in the live view (the page shows what it has).
    let model: String?
    let reasoning: String?
    let speed: TaskSpeed?
    @Environment(AppStore.self) private var store

    var body: some View {
        let mark = store.mark(of: item)
        let target = SessionMarkTarget(agent: item)
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                SessionMarkAvatarMenu(
                    agent: item.badgeAgent,
                    size: 44,
                    mark: mark,
                    cutout: Color(.secondarySystemGroupedBackground),
                    target: target,
                    accessibilityIdentifier: "agent-mark-avatar"
                )
                VStack(alignment: .leading, spacing: 3) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(verbatim: item.displayTitle)
                            .font(.headline)
                            .lineLimit(3)
                        if let mark { SessionMarkPillMenu(mark: mark, target: target) }
                    }
                    Text(verbatim: subtitle)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                    Text("Started \(Text(item.startedAt, style: .relative)) ago")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            if let line = TaskTexts.running(model: model, reasoning: reasoning) {
                Label {
                    Text(verbatim: line)
                } icon: {
                    Image(systemName: "cpu")
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("agent-model")
            }
            if let speed {
                Text(speed == .fast ? "Configured speed: Fast" : "Configured speed: Standard")
                    .font(.footnote).foregroundStyle(.secondary)
                    .accessibilityIdentifier("agent-speed")
            }
            // Only a task started from the phone is followed (the Agents tab lists every session anyway).
            // The Mac drops the follow once the first result was dealt with, and the line goes with it.
            if item.view.followed, !item.isEnded {
                Label {
                    Text("You get a notification when this Agent finishes or fails, once your computer has been idle for a while.")
                } icon: {
                    Image(systemName: "bell.fill")
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("follow-note")
            }
            SessionAwayRow(item: item)
        }
        .card()
        .sessionMarkMenu(target)
    }

    private var subtitle: String {
        let project = item.view.project.name.isEmpty ? item.view.kindLabel : item.view.project.name
        return [project, item.macName, item.view.kindLabel == project ? nil : item.view.kindLabel].compactMap { $0 }.joined(separator: " · ")
    }
}

/// A working Agent asked a question: the way to answer it.
private struct WaitingCard: View {
    let item: AgentItem
    var open: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Waiting for your answer", systemImage: "questionmark.bubble.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.orange)
            if let preview = item.view.waitingPreview, !preview.isEmpty {
                Text(verbatim: preview)
                    .font(.subheadline)
                    .lineLimit(4)
            }
            Button(action: open) {
                Text("Answer")
                    .font(.subheadline.weight(.semibold))
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 8)
            }
            .buttonStyle(.borderedProminent)
            .tint(.orange)
            .accessibilityIdentifier("answer-waiting")
        }
        .card()
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(Color.orange.opacity(0.5), lineWidth: 1))
    }
}

/// Unresolved sends and recalls remain actionable even when the queue is empty.
private struct PendingCard: View {
    let item: AgentItem
    let live: Bool
    let composer: InterjectComposer
    var onRetry: () -> Void
    var onRecalled: (String) -> Void
    var onProblem: (String) -> Void

    @Environment(AppStore.self) private var store
    @State private var busy = false

    private var canEdit: Bool {
        live && item.view.canInterject.ok && (item.view.editableInterject ?? 0) > 0
            && !composer.isDraftLocked && composer.pendingRecallId == nil
    }

    private var canWithdraw: Bool {
        live && !busy && !composer.isDraftLocked
    }

    var body: some View {
        if composer.pendingMessageId != nil && !composer.isSending {
            sendRecovery
        }
        if composer.pendingRecallId != nil {
            VStack(alignment: .leading, spacing: 10) {
                Text("Your queued draft may have been recalled on the computer. Retry loading it into the composer.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                HStack(spacing: 10) {
                    Button("Retry loading draft") { act(recall: true) }
                        .disabled(busy || !live || composer.isDraftLocked)
                        .accessibilityIdentifier("interject-recall-retry")
                    Button("Dismiss") { store.dismissPendingRecall(item) }
                        .disabled(busy || composer.isRecalling || composer.isSending)
                        .accessibilityIdentifier("interject-recall-dismiss")
                }
                .buttonStyle(.bordered)
            }
            .card()
        }
        if item.view.pendingInterject > 0 {
            queuedMessages
        }
    }

    private var sendRecovery: some View {
        VStack(alignment: .leading, spacing: 10) {
            Group {
                if composer.needsDeliveryReview {
                    Text("The computer could not confirm whether your last message was delivered. Check the original chat before sending again.")
                } else {
                    Text("The computer did not reply to your last message. You can retry without sending it twice, or check the original chat to unlock the draft.")
                }
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            HStack(spacing: 10) {
                if live && item.view.canInterject.ok && composer.canSend {
                    Button("Retry", action: onRetry)
                        .accessibilityIdentifier("interject-send-retry")
                }
                Button("I checked the original chat") { store.confirmAgentDeliveryReviewed(item) }
                    .accessibilityIdentifier("interject-send-reviewed")
            }
            .buttonStyle(.bordered)
        }
        .card()
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("interject-send-recovery")
    }

    private var queuedMessages: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("\(item.view.pendingInterject) queued", systemImage: "paperplane.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.blue)
            Group {
                if canEdit {
                    Text("The Agent reads them at its next step. Until then you can edit or withdraw them.")
                } else {
                    Text("The Agent reads them at its next step. Until then you can withdraw them.")
                }
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            HStack(spacing: 10) {
                if canEdit {
                    Button("Edit") { act(recall: true) }
                        .accessibilityIdentifier("interject-edit")
                }
                Button("Withdraw", role: .destructive) { act(recall: false) }
                    .disabled(!canWithdraw)
                    .accessibilityIdentifier("interject-withdraw")
            }
            .buttonStyle(.bordered)
            .disabled(busy || !live)
        }
        .card()
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("interject-pending")
    }

    private func act(recall: Bool) {
        busy = true
        Task {
            do {
                if recall {
                    onRecalled(try await store.recallInterject(item))
                } else {
                    try await store.clearInterject(item)
                }
            } catch {
                onProblem(error.userMessage)
            }
            busy = false
        }
    }
}
