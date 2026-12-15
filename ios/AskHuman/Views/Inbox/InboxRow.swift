import SwiftUI
import AHCore
import AHProtocol

struct InboxRow: View {
    let item: InboxItem
    let hasDraft: Bool
    /// The list is a column beside the request (a wide window): the unread dot is where the arrival animation of a new
    /// request lands, so the animation can find it, and it is held back until the bubble has become it (`ArrivalDots`).
    var landsArrival = false
    /// Sidebar density (Apple Mail unread-dot gutter and tighter horizontal gaps) when rendered inside a 320pt split column.
    var compact = false
    var group: RequestPageRow?
    private var memberIDs: Set<String> { group.map { Set($0.members.map(\.id)) } ?? [item.id] }
    private var unread: Bool { group?.unread ?? item.unread }
    /// The mark the Mac put on the session that asked (docs/specs/session-marks.md).
    private var mark: MarkView? { store.mark(of: item) }

    @Environment(AppStore.self) private var store
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @ScaledMetric(relativeTo: .subheadline) private var titleRoom: CGFloat = 72

    /// The bubble of this request is on its way to the dot.
    private var dotHeld: Bool {
        guard landsArrival, !reduceMotion else { return false }
        let ids = memberIDs
        return store.requestArrivals.contains { !$0.glowOnly && ids.contains($0.id) && !ArrivalDots.shared.reached.contains($0.id) }
    }

    var body: some View {
        let dotSize: CGFloat = compact ? 8.5 : 9.5
        let cutoutColor = compact ? Color(.secondarySystemBackground) : Color(.secondarySystemGroupedBackground)
        HStack(alignment: .top, spacing: compact ? 10 : 12) {
            ZStack {
                // Rounded placeholder socket while the arriving Agent logo is still bouncing/flying in.
                if dotHeld && group == nil {
                    RoundedRectangle(cornerRadius: 36 * 0.3, style: .continuous)
                        .fill(Color.primary.opacity(0.08))
                        .overlay {
                            RoundedRectangle(cornerRadius: 36 * 0.3, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.5)
                        }
                        .frame(width: 36, height: 36)
                }
                AgentBadge(agent: item.summary.agent, spoken: item.sessionTitle != nil, mark: mark, cutout: cutoutColor)
                    .opacity(dotHeld && group == nil ? 0 : 1)
                    .animation(.easeOut(duration: 0.15), value: dotHeld)
            }
            // Behind the badge, not behind what is held back: the arrival animation lands on the badge center.
            .background { if landsArrival { ArrivalDotMarker(keys: memberIDs) } }
            .overlay(alignment: .topTrailing) {
                Circle()
                    .fill(Color.accentColor)
                    .frame(width: dotSize, height: dotSize)
                    .padding(1.5)
                    .background(Circle().fill(cutoutColor))
                    .offset(x: 3.5, y: -3.5)
                    .opacity(unread && !dotHeld ? 1 : 0)
                    .scaleEffect(unread && !dotHeld ? 1 : 0.4)
                    .animation(.easeOut(duration: 0.16), value: dotHeld)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text("Unread"))
                    .accessibilityHidden(group == nil || !unread)
            }
            VStack(alignment: .leading, spacing: compact ? 5 : 4) {
                header
                Text(verbatim: item.summary.preview)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                if let group {
                    if group.question == nil || !flags.isEmpty || group.isSending || group.hasFailure {
                        FlowLayout(spacing: 6, lineSpacing: 4) {
                            if group.question != nil {
                                flagChips
                            } else {
                                noteTags(group)
                                if hasDraft { Chip(text: "Draft", systemImage: "pencil.line", tint: .blue) }
                            }
                            if group.isSending { sending }
                            if group.hasFailure { failure }
                        }
                    }
                } else {
                    statusLine
                }
            }
        }
        .padding(.vertical, compact ? 2 : 4)
        .accessibilityElement(children: .combine)
    }

    private var header: some View {
        let title = Text(verbatim: item.displayTitle).font(.subheadline.weight(.semibold)).lineLimit(1)
        let time = RelativeTimeText(date: item.createdAt).font(.caption).foregroundStyle(.secondary)
            .lineLimit(1).fixedSize(horizontal: true, vertical: false)
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                // Reserve a readable piece of a long title when deciding whether the metadata fits.
                title.frame(idealWidth: titleRoom, alignment: .leading)
                if let mark { MarkLabelPill(mark: mark) }
                if let group, group.question != nil { attachedCounts(group) }
                Spacer(minLength: 0)
                time
            }
            VStack(alignment: .leading, spacing: 3) {
                title
                FlowLayout(spacing: 10, lineSpacing: 2) {
                    if let mark { MarkLabelPill(mark: mark) }
                    if let group, group.question != nil { attachedCounts(group) }
                    time
                }
            }
        }
    }

    // A question leads its row. Attached messages use only the symbol and count beside the title.
    private func attachedCounts(_ group: RequestPageRow) -> some View {
        let notes = group.notes.count - group.reportCount
        let spoken = group.reportTags.map { tags in
            [tags.report.localized, tags.notes?.localized].compactMap { $0 }.joined(separator: " ") + ":"
        } ?? String(localized: "+\(notes) notes")
        return HStack(alignment: .firstTextBaseline, spacing: 6) {
            if group.reportCount > 0 {
                count(group.reportCount, symbol: "moon", ink: AwayAppearance.ink)
            }
            if notes > 0 {
                count(notes, symbol: "envelope", ink: NoteAppearance.ink)
            }
        }
        .fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: spoken))
    }

    private func count(_ value: Int, symbol: String, ink: Color) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 3) {
            Image(systemName: symbol)
            Text(verbatim: String(value)).monospacedDigit()
        }
        .font(.caption.weight(.semibold))
        .foregroundStyle(ink)
    }

    @ViewBuilder
    private func noteTags(_ group: RequestPageRow) -> some View {
        if let tags = group.reportTags {
            let report = tags.report.localized
            let notes = tags.notes?.localized
            Chip(verbatim: report, systemImage: "moon", tint: AwayAppearance.ink, fill: AwayAppearance.tint)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Text(verbatim: [report, notes].compactMap { $0 }.joined(separator: " ") + ":"))
            if let notes {
                Chip(verbatim: notes, systemImage: "envelope", tint: NoteAppearance.ink)
                    .accessibilityHidden(true)
            }
        } else {
            Chip(text: "Notes ×\(group.count)", systemImage: "envelope", tint: NoteAppearance.ink)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(Text("\(group.count) notes"))
        }
    }

    @ViewBuilder
    private var statusLine: some View {
        switch item.noteReplyRejection == nil ? item.state : .pending {
        case .sending: sending
        case .failed: failure
        case .pending:
            if !flags.isEmpty {
                FlowLayout(spacing: 6, lineSpacing: 4) {
                    flagChips
                }
            }
        }
    }

    private var flagChips: some View {
        ForEach(flags, id: \.id) { Chip(text: $0.text, systemImage: $0.symbol, tint: $0.tint, fill: $0.fill) }
    }

    private var sending: some View {
        HStack(spacing: 6) {
            ProgressView().controlSize(.mini)
            Text("Sending…").font(.caption).foregroundStyle(.secondary)
        }
    }

    private var failure: some View {
        Chip(text: "Not sent — tap to retry", systemImage: "exclamationmark.circle.fill", tint: .red)
    }

    private struct Flag {
        var id: String
        var text: LocalizedStringKey
        var symbol: String
        var tint: Color
        var fill: Color?
    }

    private var flags: [Flag] {
        var result: [Flag] = []
        if let confirm = item.view?.confirm {
            result.append(Flag(id: "confirm", text: "Confirmation", symbol: "checkmark.shield", tint: .orange))
            _ = confirm
        }
        if let ask = item.view?.ask {
            if ask.isNote {
                result.append(Flag(id: "note", text: ask.noteLabel, symbol: ask.noteSymbol, tint: ask.noteInk, fill: ask.noteChipFill))
            } else if ask.questions.count > 1 {
                result.append(Flag(id: "count", text: "\(ask.questions.count) questions", symbol: "list.number", tint: .secondary))
            }
            if ask.selectOnly && !ask.isNote {
                result.append(Flag(id: "selectOnly", text: "Choose only", symbol: "checklist", tint: .secondary))
            }
            // No flag for a recommended option: that is a property of the option (the page of the request marks
            // it beside it), and the Agents mark one in nearly every question, so on a row it told nothing.
            if !ask.message.files.isEmpty {
                result.append(Flag(id: "files", text: "\(ask.message.files.count) files", symbol: "paperclip", tint: .secondary))
            }
        }
        if hasDraft {
            result.append(Flag(id: "draft", text: "Draft", symbol: "pencil.line", tint: .blue))
        }
        return result
    }
}

private extension RequestPageRow.FoldedTag {
    var localized: String {
        switch self {
        case .report: String(localized: "Away report")
        case .reports(let n): String(localized: "Away reports ×\(n)")
        case .addedReports(let n): String(localized: "+\(n) away reports")
        case .note: String(localized: "Note")
        case .notes(let n): String(localized: "Notes ×\(n)")
        case .addedNotes(let n): String(localized: "+\(n) notes")
        }
    }
}
