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
    @State private var showsAllTitles = false

    /// How many titles the list shows before it offers the rest.
    private static let titleRowsShown = 6

    /// The titles the session has had (docs/specs/session-title-sync.md §7.5): what the phone was told by the Mac, which
    /// is asked again each time the sheet opens.
    private var titleTimeline: SessionTitleTimeline? {
        store.titleTimeline(macId: detail.macId, agentKey: detail.agentKey)
    }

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
                if let timeline = titleTimeline, timeline.hasHistory {
                    titleHistorySection(timeline)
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
        .task(id: detail.agentKey) {
            await store.refreshTitleTimeline(macId: detail.macId, agentKey: detail.agentKey)
        }
    }

    private var headerSection: some View {
        Section {
            HStack(alignment: .top, spacing: 12) {
                let mark = store.mark(macId: detail.macId, agentKey: detail.agentKey)
                AgentBadge(agent: detail.agent, size: 40, mark: mark, cutout: Color(.secondarySystemGroupedBackground))
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(verbatim: detail.sessionTitle ?? detail.agent.label)
                            .font(.headline)
                            .textSelection(.enabled)
                            .accessibilityIdentifier("session-info-title")
                        if let mark { MarkLabelPill(mark: mark) }
                    }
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

    private func titleHistorySection(_ timeline: SessionTitleTimeline) -> some View {
        let rows = timeline.rows
        let shown = showsAllTitles ? rows : Array(rows.prefix(Self.titleRowsShown))
        return Section {
            ForEach(shown) { row in
                titleRow(row)
            }
            if rows.count > Self.titleRowsShown {
                Button {
                    withAnimation { showsAllTitles.toggle() }
                } label: {
                    if showsAllTitles {
                        Text("Show less")
                    } else {
                        Text("Show all \(rows.count) titles")
                    }
                }
                .accessibilityIdentifier("session-info-title-history-more")
            }
        } header: {
            Text("Title History")
        }
    }

    private func titleRow(_ row: SessionTitleTimeline.Row) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(verbatim: row.title)
                    .font(.subheadline)
                    .textSelection(.enabled)
                if row.isCurrent {
                    Text("Now")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tint)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1)
                        .background(Color.accentColor.opacity(0.14), in: Capsule())
                }
            }
            Text(verbatim: titleCaption(row))
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("session-info-title-row")
    }

    /// When a title began and who gave it, when that is known.
    private func titleCaption(_ row: SessionTitleTimeline.Row) -> String {
        let started = row.startedAt.formatted(.dateTime.month().day().hour().minute())
        let who: String? = switch row.source {
        case .agent: String(localized: "Set by the Agent")
        case .manual: String(localized: "Renamed by you")
        case .auto: String(localized: "Automatic title")
        case nil: nil
        }
        return [started, who].compactMap { $0 }.joined(separator: " · ")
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
