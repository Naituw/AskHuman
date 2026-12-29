import SwiftUI
import AHCore
import AHProtocol

struct AgentRow: View {
    let row: AgentTreeRow
    private var item: AgentItem { row.item }
    private var topPadding: CGFloat {
        compact ? SidebarRowMetrics.sidebar.top + 2 : Self.groupedVerticalInset + 4
    }
    private var bottomPadding: CGFloat {
        compact ? SidebarRowMetrics.sidebar.bottom + 2 : Self.groupedVerticalInset + 4
    }
    private static var groupedVerticalInset: CGFloat {
        if #available(iOS 26, *) { return 15 }
        return 11
    }
    private var guides: AgentTreeGuides {
        AgentTreeGuides(
            depth: row.depth, ancestorGuides: row.ancestorGuides, isLastSibling: row.isLastSibling,
            isAdopted: row.isAdopted, hasVisibleChildren: row.hasVisibleChildren,
            elbowY: topPadding + 18, stemStartY: topPadding + 35.5
        )
    }
    var indent: CGFloat { guides.indent }
    let showMac: Bool
    var compact = false
    @Environment(AppStore.self) private var store
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var isWaiting: Bool { item.view.state == "waiting" }
    /// The mark the Mac put on this session (docs/specs/session-marks.md).
    private var mark: MarkView? { store.mark(of: item) }

    private var statusDotColor: Color? {
        if item.view.waitingSupervisor && !isWaiting { return .indigo }
        return switch item.view.state {
        case "working": .green
        case "waiting": .orange
        case "ended": nil
        default: item.isWaitingOnBackgroundWork ? .blue : Color(.systemGray)
        }
    }

    var body: some View {
        let cutoutColor = compact ? Color(.secondarySystemBackground) : Color(.secondarySystemGroupedBackground)
        HStack(alignment: .top, spacing: compact ? 11 : 10) {
            TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !isWaiting || reduceMotion)) { context in
                let bounce: CGFloat = isWaiting && !reduceMotion
                    ? -2.5 * (sin(context.date.timeIntervalSinceReferenceDate * (.pi / 0.65)) * 0.5 + 0.5)
                    : 0
                AgentBadge(agent: item.badgeAgent, mark: mark, cutout: cutoutColor)
                    .offset(y: bounce)
                    // The corner below the avatar is the mark's, so the state sits at the top (as on the Mac).
                    .overlay(alignment: .topTrailing) {
                        if let statusDotColor {
                            Circle()
                                .fill(statusDotColor)
                                .frame(width: 9, height: 9)
                                .padding(1.5)
                                .background(Circle().fill(cutoutColor))
                                .offset(x: 3, y: -3)
                                .accessibilityHidden(true)
                        }
                    }
            }
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(verbatim: item.displayTitle)
                        .font(.subheadline.weight(.semibold))
                        .lineLimit(1)
                    if let mark { MarkLabelPill(mark: mark) }
                    Spacer(minLength: 6)
                    // Read only: the Mac tells the phone about this Agent's first result.
                    if item.view.followed, !item.isEnded {
                        Image(systemName: "bell.fill")
                            .imageScale(.small)
                            .foregroundStyle(.secondary)
                            .accessibilityLabel("Will notify you")
                    }
                    // A working Agent nobody watches is not told to the phone step by step, so this time would be old.
                    if store.showsLiveActivity(of: item) {
                        RelativeTimeText(date: item.lastActivity)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                }
                HStack(spacing: 4) {
                    if row.childDirectory != nil { Image(systemName: "folder") }
                    Text(verbatim: subtitle).lineLimit(1)
                }
                .font(.footnote)
                .foregroundStyle(.secondary)
                if item.view.state == "waiting", let preview = item.view.waitingPreview, !preview.isEmpty {
                    Text(verbatim: preview)
                        .font(.subheadline)
                        .lineLimit(2)
                }
                FlowLayout(spacing: 6, lineSpacing: 4) {
                    if let title = item.resultTitle, item.showsLastResult {
                        Chip(text: title, tint: item.resultColor)
                    }
                    Chip(text: item.stateTitle, tint: item.stateColor)
                    if item.view.waitingSupervisor {
                        Chip(text: "Waiting for parent", systemImage: "bubble.left", tint: .indigo)
                    }
                    switch (item.view.parentSessionId, item.view.supervisorSessionId) {
                    case (.some, nil) where item.view.silent:
                        if let label = item.view.spawnLabel, !label.isEmpty {
                            Chip(verbatim: label, systemImage: "arrow.turn.down.right")
                            Chip(text: "Silent", systemImage: "bell.slash")
                        } else {
                            Chip(text: "Silent", systemImage: "arrow.turn.down.right")
                        }
                    case (nil, nil) where item.view.silent:
                        Chip(text: "Silent", systemImage: "bell.slash")
                    case (nil, .some),
                         (.some, .some) where row.isAdopted:
                        Chip(text: "Supervised", systemImage: "link", tint: .indigo)
                    case (.some, nil) where !item.isEnded || !item.view.spawnedByCollab:
                        Chip(text: "From parent", systemImage: "arrow.triangle.branch")
                    case (.some, _):
                        if let label = item.view.spawnLabel, !label.isEmpty {
                            Chip(verbatim: label, systemImage: "arrow.turn.down.right")
                        } else {
                            Chip(text: "Sub-agent", systemImage: "arrow.turn.down.right")
                        }
                    case (nil, nil):
                        EmptyView()
                    }
                    if store.isEscalatedWaiting(item) {
                        Chip(text: "Escalated while away", systemImage: "moon.fill", tint: .orange)
                    }
                    switch store.sessionMode(of: item) {
                    case .mute: Chip(text: "Not using AskHuman", systemImage: "bell.slash")
                    case .away: Chip(text: "Away", systemImage: "moon.fill", tint: AwayStyle.tint)
                    case .follow, .normal: EmptyView()
                    }
                    if item.view.state == "working", store.showsLiveActivity(of: item) {
                        if let tool = item.view.currentTool, !tool.isEmpty {
                            // The tool may carry a whole command: the chip shortens it to the row.
                            Chip(verbatim: tool, systemImage: "wrench.and.screwdriver")
                        }
                        if item.view.turnSteps > 0 {
                            Chip(text: "\(item.view.turnSteps) steps", systemImage: "list.bullet")
                        }
                    }
                    if item.view.pendingInterject > 0 {
                        Chip(text: "\(item.view.pendingInterject) queued", systemImage: "paperplane", tint: .blue)
                    }
                }
                if item.lastTurnFellShort, item.showsLastResult, let reason = item.resultReason {
                    Text(verbatim: reason).font(.footnote).foregroundStyle(.secondary).lineLimit(2)
                }
            }
        }
        .padding(.top, topPadding)
        .padding(.bottom, bottomPadding)
        .frame(maxHeight: .infinity, alignment: .top)
        .modifier(guides)
        .accessibilityElement(children: .combine)
    }

    private var subtitle: String {
        let directory = row.childDirectory?.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init)
        var parts = [directory ?? (item.view.project.name.isEmpty ? item.view.kindLabel : item.view.project.name)]
        if showMac { parts.append(item.macName) }
        return parts.joined(separator: " · ")
    }
}

struct AgentFoldDisclosureRow: View {
    let row: AgentFoldRow
    let compact: Bool
    let action: () -> Void
    @Environment(\.defaultMinListRowHeight) private var minRowHeight

    private var guides: AgentTreeGuides {
        AgentTreeGuides(depth: row.depth, ancestorGuides: row.ancestorGuides, isLastSibling: row.isLastSibling)
    }
    var indent: CGFloat { guides.indent }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: row.isExpanded ? "chevron.down" : "chevron.right")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.tertiary)
                    .frame(width: 12)
                if !row.previewAgents.isEmpty {
                    AgentBadgeStack(kinds: row.previewAgents)
                }
                Text(summary)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.vertical, compact ? 9 : 11)
            .frame(minHeight: minRowHeight, maxHeight: .infinity)
            .modifier(guides)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("agent-fold-\(row.parentId)")
    }

    private var summary: LocalizedStringKey {
        if row.sectionId == "ended" || (row.sectionId == "idle" && row.endedCount == 0) {
            return "\(row.totalCount) sub-sessions"
        }
        if row.endedCount == 0 { return "\(row.idleCount) idle sub-sessions" }
        if row.idleCount == 0 { return "\(row.endedCount) ended sub-sessions" }
        return "\(row.totalCount) sub-sessions (\(row.idleCount) idle, \(row.endedCount) ended)"
    }
}

private struct AgentTreeGuides: ViewModifier {
    private static let maxVisualDepth = 3
    /// Half the 36pt `AgentBadge` width so each parent's downward stem and its direct children's
    /// vertical rail share the exact horizontal center of the parent avatar.
    private static let stemOffset: CGFloat = 18
    /// Indent per nesting level (`stemOffset` + 8pt horizontal elbow to the child badge or chevron).
    private static let step: CGFloat = 26

    let depth: Int
    let ancestorGuides: [Bool]
    let isLastSibling: Bool
    var isAdopted = false
    var hasVisibleChildren = false
    var elbowY: CGFloat?
    var stemStartY: CGFloat?

    private var visualDepth: Int { min(depth, Self.maxVisualDepth) }
    var indent: CGFloat { CGFloat(visualDepth) * Self.step }
    private var drawsChildStem: Bool { hasVisibleChildren && depth < Self.maxVisualDepth }

    func body(content: Content) -> some View {
        let canvasWidth = drawsChildStem ? indent + Self.stemOffset + 1 : indent
        content.padding(.leading, indent).background(alignment: .leading) {
            if depth > 0 || drawsChildStem {
                Canvas { context, size in
                    let rail = GraphicsContext.Shading.color(.secondary.opacity(0.45))
                    if depth > 0 {
                        for (index, show) in ancestorGuides.prefix(Self.maxVisualDepth - 1).enumerated() where show {
                            let x = CGFloat(index) * Self.step + Self.stemOffset
                            var path = Path()
                            path.move(to: CGPoint(x: x, y: 0))
                            path.addLine(to: CGPoint(x: x, y: size.height))
                            context.stroke(path, with: rail, lineWidth: 1)
                        }
                        let x = CGFloat(visualDepth - 1) * Self.step + Self.stemOffset
                        let y = elbowY ?? size.height / 2
                        let continuesDown = !isLastSibling || (hasVisibleChildren && depth >= Self.maxVisualDepth)
                        var edge = Path()
                        if continuesDown {
                            edge.move(to: CGPoint(x: x, y: 0))
                            edge.addLine(to: CGPoint(x: x, y: size.height))
                            edge.move(to: CGPoint(x: isAdopted ? x : x + 0.5, y: y))
                            edge.addLine(to: CGPoint(x: indent, y: y))
                        } else {
                            edge.move(to: CGPoint(x: x, y: 0))
                            edge.addLine(to: CGPoint(x: x, y: y))
                            edge.addLine(to: CGPoint(x: indent, y: y))
                        }
                        context.stroke(edge, with: rail, style: StrokeStyle(lineWidth: 1, dash: isAdopted ? [3, 2] : []))
                    }
                    if drawsChildStem, let startY = stemStartY, startY < size.height {
                        let stemX = indent + Self.stemOffset
                        var stem = Path()
                        stem.move(to: CGPoint(x: stemX, y: startY))
                        stem.addLine(to: CGPoint(x: stemX, y: size.height))
                        context.stroke(stem, with: rail, lineWidth: 1)
                    }
                }
                .frame(width: canvasWidth)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
    }
}
