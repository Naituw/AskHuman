import SwiftUI
import AHCore
import AHProtocol

struct AgentRow: View {
    let row: AgentTreeRow
    private var item: AgentItem { row.item }
    var indent: CGFloat { CGFloat(min(row.depth, 3)) * 14 }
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
        case "idle": Color(.systemGray)
        default: nil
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
        .padding(.vertical, compact ? 2 : 4)
        .padding(.leading, indent)
        .overlay(alignment: .leading) {
            if row.depth > 0 {
                Canvas { context, size in
                    let rail = GraphicsContext.Shading.color(.secondary.opacity(0.45))
                    for (index, show) in row.ancestorGuides.prefix(2).enumerated() where show {
                        let x = CGFloat(index) * 14 + 7
                        var path = Path()
                        path.move(to: CGPoint(x: x, y: 0))
                        path.addLine(to: CGPoint(x: x, y: size.height))
                        context.stroke(path, with: rail, lineWidth: 1)
                    }
                    let x = indent - 7
                    let y: CGFloat = compact ? 20 : 22
                    var edge = Path()
                    edge.move(to: CGPoint(x: x, y: 0))
                    edge.addLine(to: CGPoint(x: x, y: row.isLastSibling ? y : size.height))
                    edge.move(to: CGPoint(x: x, y: y))
                    edge.addLine(to: CGPoint(x: indent, y: y))
                    context.stroke(edge, with: rail, style: StrokeStyle(lineWidth: 1, dash: row.isAdopted ? [3, 2] : []))
                }
                .frame(width: indent)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private var subtitle: String {
        let directory = row.childDirectory?.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init)
        var parts = [directory ?? (item.view.project.name.isEmpty ? item.view.kindLabel : item.view.project.name)]
        if showMac { parts.append(item.macName) }
        return parts.joined(separator: " · ")
    }
}
