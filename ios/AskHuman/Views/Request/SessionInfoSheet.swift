import SwiftUI
import UIKit
import AHCore
import AHProtocol
import AHStore

/// Snapshot of a request's session metadata shown in the half-sheet when the user taps the header.
struct SessionInfoDetail: Equatable {
    let macId: String
    let macName: String
    let agent: AgentRef
    let projectName: String
    let sessionTitle: String?
    let agentKey: String?
    let info: RequestSessionInfo?

    init(item: InboxItem) {
        self.macId = item.macId
        self.macName = item.macName
        self.agent = item.summary.agent
        self.projectName = item.summary.project.name
        self.sessionTitle = item.sessionTitle
        self.agentKey = item.view?.agentKey
        self.info = item.view?.sessionInfo
    }

    init(entry: HistoryEntry) {
        self.macId = entry.macId
        self.macName = entry.macName
        self.agent = entry.request.agent
        self.projectName = entry.request.project.name
        self.sessionTitle = SessionTitle.clean(entry.request.sessionTitle)
        self.agentKey = entry.request.agentKey
        self.info = entry.request.sessionInfo
    }

    var sessionId: String? { TaskTexts.sessionId(from: agentKey) }

    var hasModelSection: Bool {
        guard let info else { return false }
        return info.model != nil || info.reasoning != nil || info.speed != nil || info.maxMode == true || info.context != nil
    }

    var hasSessionSection: Bool {
        (info?.workspace.map { !$0.isEmpty } ?? false) || sessionId != nil
    }
}

/// Small warning capsule for Cursor Max mode (billed at API rates on request-based plans).
struct MaxModeBadge: View {
    var body: some View {
        Text(verbatim: "Max")
            .font(.caption2.weight(.bold))
            .foregroundStyle(.red)
            .padding(.horizontal, 5)
            .padding(.vertical, 1)
            .background(Color.red.opacity(0.14), in: Capsule())
            .accessibilityIdentifier("session-max-badge")
    }
}

/// Subtle filled-circle chevron placed inline right beside header text to open SessionInfoSheet.
struct SessionInfoDisclosureButton: View {
    var font: Font = .caption
    let accessibilityIdentifier: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: "chevron.right.circle.fill")
                .font(font)
                .symbolRenderingMode(.hierarchical)
                .foregroundStyle(.secondary)
        }
        .buttonStyle(.plain)
        .fixedSize()
        .accessibilityLabel("Session Info")
        .accessibilityIdentifier(accessibilityIdentifier)
    }
}

/// Half-sheet with full session metadata (model, effort, speed, Max mode, context usage, workspace
/// path, session ID) and a jump link to the live Agent detail view when available.
struct SessionInfoSheet: View {
    let detail: SessionInfoDetail
    @Environment(AppStore.self) private var store
    @Environment(\.dismiss) private var dismiss
    @State private var copiedField: String?

    private var liveAgentKey: String? {
        guard let key = detail.agentKey, store.state.agent(macId: detail.macId, agentKey: key) != nil else {
            return nil
        }
        return key
    }

    private var originLine: String {
        [detail.agent.label, detail.projectName, detail.macName]
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
    }

    var body: some View {
        NavigationStack {
            List {
                headerSection
                if detail.hasModelSection, let info = detail.info {
                    modelSection(info)
                }
                if detail.hasSessionSection {
                    sessionSection
                }
                if let key = liveAgentKey {
                    Section {
                        Button {
                            dismiss()
                            store.openAgent(macId: detail.macId, agentKey: key)
                        } label: {
                            Label("View Live Agent", systemImage: "waveform.path.ecg")
                        }
                        .accessibilityIdentifier("session-info-open-agent")
                    }
                }
            }
            .listStyle(.insetGrouped)
            .navigationTitle("Session Info")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    CloseToolbarButton { dismiss() }
                        .accessibilityIdentifier("session-info-done")
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .accessibilityIdentifier("session-info-sheet")
    }

    private var headerSection: some View {
        Section {
            HStack(alignment: .top, spacing: 12) {
                AgentBadge(agent: detail.agent, size: 40)
                VStack(alignment: .leading, spacing: 4) {
                    Text(verbatim: detail.sessionTitle ?? detail.agent.label)
                        .font(.headline)
                        .textSelection(.enabled)
                        .accessibilityIdentifier("session-info-title")
                    Text(verbatim: originLine)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(.vertical, 2)
        }
    }

    @ViewBuilder
    private func modelSection(_ info: RequestSessionInfo) -> some View {
        Section {
            if let model = info.model {
                LabeledContent("Model") {
                    HStack(spacing: 6) {
                        Text(verbatim: model)
                            .multilineTextAlignment(.trailing)
                            .textSelection(.enabled)
                        if info.maxMode == true {
                            MaxModeBadge()
                        }
                    }
                }
                .accessibilityIdentifier("session-info-model")
            } else if info.maxMode == true {
                LabeledContent("Max Mode") {
                    MaxModeBadge()
                }
            }
            if let reasoning = info.reasoning {
                LabeledContent("Reasoning", value: TaskTexts.effort(reasoning))
                    .accessibilityIdentifier("session-info-reasoning")
            }
            if let speed = info.speed {
                LabeledContent("Speed") {
                    Text(speed == .fast ? "Fast" : "Standard")
                }
                .accessibilityIdentifier("session-info-speed")
            }
            if let ctx = info.context {
                VStack(alignment: .leading, spacing: 4) {
                    LabeledContent("Context") {
                        Text("\(ctx.remainingPercent)% left")
                            .foregroundStyle(ctx.remainingPercent <= 15 ? .orange : .secondary)
                    }
                    HStack(spacing: 6) {
                        Text(verbatim: "\(TaskTexts.tokenCount(ctx.usedTokens)) / \(TaskTexts.tokenCount(ctx.windowTokens))")
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(.secondary)
                        if ctx.estimated {
                            Text("Estimated")
                                .font(.caption)
                                .foregroundStyle(.tertiary)
                        }
                    }
                }
                .accessibilityIdentifier("session-info-context")
            }
        } footer: {
            if let reportedMs = info.reportedAt {
                let date = Date(timeIntervalSince1970: TimeInterval(reportedMs) / 1000)
                Text("Reported \(date.formatted(.dateTime.month().day().hour().minute()))")
            }
        }
    }

    private var sessionSection: some View {
        Section {
            if let workspace = detail.info?.workspace, !workspace.isEmpty {
                copyableRow(title: String(localized: "Workspace"), value: workspace, field: "workspace")
                    .accessibilityIdentifier("session-info-workspace")
            }
            if let sid = detail.sessionId {
                copyableRow(title: String(localized: "Session ID"), value: sid, field: "sessionId")
                    .accessibilityIdentifier("session-info-session-id")
            }
        }
    }

    private func copyableRow(title: String, value: String, field: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(verbatim: title)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button {
                    copy(value, field: field)
                } label: {
                    Label(
                        copiedField == field ? String(localized: "Copied") : String(localized: "Copy"),
                        systemImage: copiedField == field ? "checkmark" : "doc.on.doc"
                    )
                    .font(.caption)
                }
                .buttonStyle(.borderless)
                .accessibilityIdentifier("session-info-copy-\(field)")
            }
            Text(verbatim: value)
                .font(.footnote.monospaced())
                .foregroundStyle(.primary)
                .textSelection(.enabled)
        }
        .padding(.vertical, 2)
    }

    private func copy(_ value: String, field: String) {
        UIPasteboard.general.string = value
        copiedField = field
        Task {
            try? await Task.sleep(for: .seconds(1.5))
            if copiedField == field { copiedField = nil }
        }
    }
}
