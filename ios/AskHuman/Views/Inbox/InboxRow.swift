import SwiftUI
import AHCore
import AHMarkdown
import AHProtocol

struct InboxRow: View {
    let item: InboxItem
    let hasDraft: Bool
    /// The list is a column beside the request (a wide window): the unread dot is where the arrival animation of a new
    /// request lands, so the animation can find it, and it is held back until the bubble has become it (`ArrivalDots`).
    var landsArrival = false
    /// Compact sidebar density (tighter unread gutter and 34pt badge) when rendered inside a 320pt split column.
    var compact = false
    var group: RequestPageRow?
    private var memberIDs: Set<String> { group.map { Set($0.members.map(\.id)) } ?? [item.id] }
    private var unread: Bool { group?.unread ?? item.unread }

    @Environment(AppStore.self) private var store
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// The bubble of this request is on its way to the dot.
    private var dotHeld: Bool {
        guard landsArrival, !reduceMotion else { return false }
        let ids = memberIDs
        return store.requestArrivals.contains { ids.contains($0.id) && !ArrivalDots.shared.reached.contains($0.id) }
    }

    var body: some View {
        let dotSize: CGFloat = compact ? 7 : 9
        let dotGap: CGFloat = compact ? 6 : 10
        let badgeSize: CGFloat = compact ? 34 : 36
        HStack(alignment: .top, spacing: 10) {
            HStack(alignment: .top, spacing: dotGap) {
                Circle()
                    .fill(Color.accentColor)
                    .frame(width: dotSize, height: dotSize)
                    .opacity(unread && !dotHeld ? 1 : 0)
                    .animation(.easeOut(duration: 0.15), value: dotHeld)
                    // Behind the dot, not behind what is held back: the animation measures the marker.
                    .background { if landsArrival { ArrivalDotMarker(keys: memberIDs) } }
                    .padding(.top, compact ? 13 : 14)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Text("Unread"))
                    .accessibilityHidden(group == nil || !unread)
                AgentBadge(agent: item.summary.agent, size: badgeSize, spoken: item.sessionTitle != nil)
            }
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    // The session's title names the request; the Agent is told by its logo. Without a title the
                    // Agent's name leads, as before.
                    Text(verbatim: item.displayTitle)
                        .font(.subheadline.weight(.semibold))
                        .lineLimit(1)
                    Spacer(minLength: 6)
                    RelativeTimeText(date: item.createdAt)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .fixedSize(horizontal: true, vertical: false)
                }
                Text(MarkdownParser.plainText(item.summary.preview))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                if let group {
                    FlowLayout(spacing: 6, lineSpacing: 4) {
                        if let tags = group.reportTags {
                            let report = tags.report.localized
                            let notes = tags.notes?.localized
                            Chip(verbatim: report, systemImage: "moon", tint: AwayAppearance.ink, fill: AwayAppearance.tint)
                                .accessibilityElement(children: .ignore)
                                .accessibilityLabel(Text(verbatim: [report, notes].compactMap { $0 }.joined(separator: " ") + ":"))
                            if let notes {
                                Chip(verbatim: notes, systemImage: group.question == nil ? "envelope" : "square.stack", tint: NoteAppearance.ink)
                                    .accessibilityHidden(true)
                            }
                        } else if group.question != nil {
                            Chip(text: "+\(group.notes.count) notes", systemImage: "square.stack", tint: NoteAppearance.ink)
                                .accessibilityElement(children: .ignore)
                                .accessibilityLabel(Text("+\(group.notes.count) notes"))
                        } else {
                            Chip(text: "Notes ×\(group.count)", systemImage: "envelope", tint: NoteAppearance.ink)
                                .accessibilityElement(children: .ignore)
                                .accessibilityLabel(Text("\(group.count) notes"))
                        }
                        if group.question != nil {
                            flagChips
                        } else if hasDraft {
                            Chip(text: "Draft", systemImage: "pencil.line", tint: .blue)
                        }
                        if group.isSending { sending }
                        if group.hasFailure { failure }
                    }
                } else {
                    statusLine
                }
            }
        }
        .padding(.vertical, compact ? 2 : 4)
        .accessibilityElement(children: .combine)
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
