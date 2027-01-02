import SwiftUI
import AHCore
import AHMarkdown
import AHProtocol

// The earlier exchanges of a request's session, above the request (docs/specs/ios-session-history.md §4): cards that open
// in place, a row that says why the list ends, and the way back to the request.

/// The thread region of a request page: nothing (not even a gap) until the history was asked for.
///
/// It sits outside everything the page dims or disables once the request has ended: the exchanges of an ended request
/// can still be read.
struct SessionThreadView: View {
    let history: RequestHistory
    private var thread: SessionThread { history.thread }

    var body: some View {
        if history.showsThread {
            let newest = thread.items.last?.id
            let state = history.stateRow
            VStack(spacing: 12) {
                // The row is centred on the page's width, as the header of the pull is (`PullHeaderView` lies across the
                // scroll view's safe area): the words must not move sideways when the row replaces the header. The margins
                // of the cards below are not symmetric on every screen (none on the right of a folding phone's outer
                // screen, where its vertical bar is), so the row keeps to the page and not to them.
                if let state {
                    SessionStateRow(kind: state) { Task { await history.retry() } }
                        .readableWidth()
                        .padding(.horizontal)
                }
                if !thread.items.isEmpty {
                    VStack(alignment: .leading, spacing: 12) {
                        ForEach(thread.items) { exchange in
                            SessionExchangeCard(exchange: exchange, macId: history.macId)
                                .background { if exchange.id == newest { SessionThreadAnchor(name: "thread-newest") } }
                        }
                        CurrentRequestDivider()
                    }
                    .readableWidth()
                    .pageMargins()
                }
            }
            // The row at the top is the margin there: it stands where the room of the pull's header was, and as tall.
            .padding(.top, state == nil ? 16 : 0)
            // With nothing but the row, the thread is exactly the room that was held for the load.
            .padding(.bottom, thread.items.isEmpty ? 0 : 4)
        }
    }
}

/// What stands above the thread's first exchange (S19): the loading line while a pull's load is on its way, the row that
/// says the Mac could not be reached, or the one that says there is nothing earlier. All are as tall as the header of the
/// pull was, so that the line, and whatever replaces it, stay where they are.
private struct SessionStateRow: View {
    let kind: RequestHistory.StateRow
    let retry: () -> Void
    @ScaledMetric(relativeTo: .footnote) private var height: CGFloat = 64

    var body: some View {
        content
            .frame(maxWidth: .infinity, minHeight: height)
    }

    @ViewBuilder
    private var content: some View {
        switch kind {
        case .loading:
            HStack(spacing: 6) {
                Image(systemName: "clock.arrow.circlepath").accessibilityHidden(true)
                ShimmerText("Loading history…")
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("session-thread-loading")
        case .failed:
            SessionThreadErrorRow(retry: retry)
        case .start:
            Text("No earlier records")
                .font(.footnote)
                .foregroundStyle(.secondary)
                .accessibilityIdentifier("session-thread-start")
        }
    }
}

extension View {
    /// Gives the request room to stay where it is while a thread is above it: see `RequestRoom`.
    func requestRoom(_ history: RequestHistory?) -> some View { modifier(RequestRoom(history: history)) }
}

/// While there is a thread above the request, the request's area is at least as tall as the part of the screen it is seen
/// in.
///
/// A short request has nothing below it to scroll over. Without the room the page could not be scrolled so that the
/// request stays where it was (a pull) or the newest exchange is at the top (the menu): UIKit lets an offset past the end
/// of the content stand, whether it is brought back before the next touch depends on timing, and a page that rests out of
/// its range jumps at the first touch. With it, every place the page is scrolled to is within the range, and a short
/// page looks as it always did: the request at the top, empty below.
///
/// The structure is the same whether or not there is a thread (nothing under it is rebuilt when the thread comes in).
///
/// The request itself is laid out at the height it needs, whatever the `ZStack` offers it: the room only makes the area at
/// least as tall as the screen, it must not size the request. Left to take the height the `ZStack` offers (the height it
/// measured the request at, offered again and then again as the request gives some back), the stack of question cards
/// would share that height out among the cards that can shrink, least flexible first, and a card that is taller than the
/// next but has fewer lines to give up would end up with less than it needs: its options that break lines are cut to
/// one line (with an ellipsis) while the next card shows every line. See `docs/specs/ios-session-history.md` §7.3 and
/// `AskHumanOptionLayoutUITests`.
private struct RequestRoom: ViewModifier {
    let history: RequestHistory?

    func body(content: Content) -> some View {
        // Read here, where the view is observed: the frame closure below runs during layout, which observes nothing.
        let room = history?.showsThread ?? false
        ZStack(alignment: .top) {
            Color.clear.containerRelativeFrame(.vertical) { length, _ in room ? length : 0 }
            content.fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Where the thread ends and the request itself begins.
private struct CurrentRequestDivider: View {
    var body: some View {
        HStack(spacing: 10) {
            line
            Text("Current request").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            line
        }
        .padding(.top, 4)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
        .accessibilityIdentifier("session-thread-current")
    }

    private var line: some View {
        Capsule().fill(Color.secondary.opacity(0.35)).frame(height: 1).frame(maxWidth: .infinity)
    }
}

/// The Mac could not be reached (offline, or it did not answer): what was loaded stays, and asking again tries once more.
private struct SessionThreadErrorRow: View {
    let retry: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "wifi.exclamationmark").foregroundStyle(.orange)
            Text("Can't reach the device").font(.subheadline).foregroundStyle(.secondary)
            Spacer(minLength: 8)
            Button("Try again", action: retry)
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityIdentifier("session-thread-retry")
        }
        .card(padding: 12)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("session-thread-error")
    }
}

// MARK: a card

/// One exchange: when and where it was answered, what the Agent said, and each question with its answer. A tap opens it in
/// place (the whole message, every question, the counts of what was attached) and closes it again.
///
/// An exchange with pictures (docs/specs/ios-history-pictures.md) shows a row of them under the message while it is folded
/// (HP3), the message's pictures as a grid and each answer's under the answer when it is open (HP4). A tap on a picture
/// opens the viewer and does not open the card.
private struct SessionExchangeCard: View {
    let exchange: SessionExchange
    /// The Mac the exchange is from: a picture's original is fetched from it.
    let macId: String
    @State private var expanded = false
    /// The search of the page the card is on (see `Find/`).
    @Environment(\.findSession) private var findSession
    /// The picture just tapped: it opens the viewer, or says why there is nothing to open.
    @State private var tapped: AssetRef?
    /// About four lines of the message, whatever the text size.
    @ScaledMetric(relativeTo: .subheadline) private var foldHeight: CGFloat = 84
    /// Questions a folded card names; the rest are counted.
    private static let foldedQuestions = 2

    private var automatic: Bool { SessionChannel.isAutomatic(exchange.channel) }

    var body: some View {
        let pictures = HistoryPictures(exchange)
        let segmented = exchange.isNote || !pictures.isEmpty
        VStack(alignment: .leading, spacing: 8) {
            if segmented {
                segmentedContent(pictures)
            } else {
                heading
                if !exchange.message.isEmpty { message }
                questions(pictures)
                if expanded { extras(pictures) }
            }
        }
        // A folded card cuts what it holds short (a few lines of the message, the first two questions): only an open one
        // takes part in the search of the page, so that no hit is counted where it cannot be seen.
        .environment(\.findSession, expanded ? findSession : nil)
        .todoLinks(macId: macId, refs: exchange.refs)
        .agentLinks(macId: macId, refs: exchange.refs)
        .card()
        // An answer the Mac gave by itself (away or mute) is there to explain what the Agent did, not to be weighed.
        .opacity(automatic ? 0.6 : 1)
        .contentShape(Rectangle())
        .onTapGesture { toggle() }
        .modifier(CardSpeech(segmented: segmented, label: spoken, expanded: expanded, toggle: toggle))
        .accessibilityIdentifier("session-exchange")
        .historyPictureOpening(
            macId: macId,
            pictures: pictures.all,
            readonlyMarksByAssetId: Dictionary(
                uniqueKeysWithValues: exchange.attachmentAnnotations.compactMap { group in
                    guard group.kind == "image", let pid = group.pictureId, !group.marks.isEmpty else { return nil }
                    return (pid, group.marks)
                }
            ),
            tapped: $tapped
        )
    }

    private func toggle() {
        withAnimation(.easeInOut(duration: 0.2)) { expanded.toggle() }
    }

    /// A card with pictures exposes their buttons. A note also exposes its result as a separate spoken stop.
    @ViewBuilder
    private func segmentedContent(_ pictures: HistoryPictures) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            heading
            if !exchange.message.isEmpty { message }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(headSpoken)
        .accessibilityValue(expanded ? Text("Expanded") : Text("Collapsed"))
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { toggle() }
        if expanded {
            if !pictures.message.isEmpty { HistoryPictureGrid(macId: macId, pictures: pictures.message) { tapped = $0 } }
        } else if !pictures.isEmpty {
            HistoryPictureStrip(macId: macId, pictures: pictures.all) { tapped = $0 }
        }
        if exchange.isNote { noteResponse } else { questions(pictures) }
        if expanded { extras(pictures) }
    }

    // MARK: header

    private var header: String {
        var parts = [SessionTime.label(exchange.at), SessionChannel.name(exchange.channel)]
        if automatic { parts.append(String(localized: "Automatic reply")) }
        return parts.joined(separator: " · ")
    }

    @ViewBuilder
    private var heading: some View {
        if exchange.isNote {
            HStack(spacing: 6) {
                Text(verbatim: header).font(.caption).foregroundStyle(.secondary)
                exchange.noteChip
            }
        } else {
            Text(verbatim: header).font(.caption).foregroundStyle(.secondary)
        }
    }

    // MARK: message

    @ViewBuilder
    private var message: some View {
        if expanded, exchange.markdown, !exchange.inlineAssets.isEmpty {
            WebMarkdownView(text: exchange.message)
                .inlineFiles(macId: macId, refs: exchange.inlineAssets)
        } else if expanded {
            messageBody(exchange.message)
        } else if exchange.markdown {
            let shown = Self.folded(exchange.message)
            // The whole message when it is short; four lines that fade out when it is not.
            ViewThatFits(in: .vertical) {
                messageBody(shown)
                messageBody(shown)
                    .frame(height: foldHeight, alignment: .top)
                    .clipped()
                    .mask(
                        LinearGradient(
                            stops: [.init(color: .black, location: 0), .init(color: .black, location: 0.65), .init(color: .clear, location: 1)],
                            startPoint: .top, endPoint: .bottom
                        )
                    )
            }
            .frame(maxHeight: foldHeight, alignment: .top)
        } else {
            Text(verbatim: exchange.message).font(.subheadline).lineLimit(4).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder
    private func messageBody(_ text: String) -> some View {
        if exchange.markdown {
            MarkdownView(text: text, baseFont: .subheadline)
        } else {
            FindableText(text: text).font(.subheadline).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    /// A long message is cut before it is drawn: a folded card shows four lines of it, and a report of thousands of
    /// characters would be laid out for nothing.
    private static func folded(_ text: String) -> String {
        guard text.count > 700 else { return text }
        let head = String(text.prefix(600))
        if let cut = head.lastIndex(of: "\n") { return String(head[..<cut]) }
        return head
    }

    // MARK: questions

    @ViewBuilder
    private func questions(_ pictures: HistoryPictures) -> some View {
        let all = exchange.qs
        let shown = expanded ? all : Array(all.prefix(Self.foldedQuestions))
        let segmented = !pictures.isEmpty
        ForEach(Array(shown.enumerated()), id: \.offset) { _, question in
            VStack(alignment: .leading, spacing: 2) {
                VStack(alignment: .leading, spacing: 2) {
                    questionText(question)
                    answer(of: question)
                }
                .modifier(SpokenStop(label: questionSpoken(question), enabled: segmented))
                if expanded, !question.pictures.isEmpty {
                    HistoryPictureGrid(macId: macId, pictures: question.pictures) { tapped = $0 }.padding(.vertical, 4)
                }
                if expanded { counts(of: question) }
            }
        }
        if !expanded, all.count > Self.foldedQuestions {
            Text("\(all.count - Self.foldedQuestions) more questions").font(.footnote).foregroundStyle(.secondary)
        }
    }

    @ViewBuilder
    private func questionText(_ question: SessionQuestion) -> some View {
        if !expanded {
            Text(verbatim: question.text).font(.subheadline.weight(.medium)).lineLimit(1)
        } else if exchange.markdown {
            MarkdownView(text: question.text, baseFont: .subheadline.weight(.medium))
        } else {
            FindableText(text: question.text).font(.subheadline.weight(.medium)).textSelection(.enabled)
        }
    }

    @ViewBuilder
    private func answer(of question: SessionQuestion) -> some View {
        let written = question.input.flatMap { $0.isEmpty ? nil : $0 }
        if question.selected.isEmpty, written == nil {
            Text("Not answered").font(.subheadline).foregroundStyle(.tertiary)
        } else if expanded {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(Array(question.selected.enumerated()), id: \.offset) { _, option in
                    FindableText(text: "✓ " + option).font(.subheadline).foregroundStyle(.secondary).textSelection(.enabled)
                }
                if let written {
                    FindableText(text: written).font(.subheadline).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            Text(verbatim: "✓ " + (question.selected + (written.map { [$0] } ?? [])).joined(separator: " · "))
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .lineLimit(2)
        }
    }

    // MARK: what was attached

    @ViewBuilder
    private var noteResponse: some View {
        if let reply = exchange.noteReply {
            let counts = [
                reply.attachments > 0 ? String(localized: "\(reply.attachments) attachments") : nil,
                reply.notes > 0 ? String(localized: "\(reply.notes) annotations") : nil,
            ].compactMap { $0 }.joined(separator: " · ")
            let block = HistoryNoteReply(text: reply.text, delivery: reply.delivery, expanded: expanded, textFont: .subheadline) {
                if !counts.isEmpty {
                    Label { Text(verbatim: counts) } icon: { Image(systemName: "paperclip") }
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            }
            let replySpoken = reply.text.isEmpty ? String(localized: "Your reply") : String(localized: "Reply: \(reply.text)")
            let label = [replySpoken, block.deliveryLabel, counts.isEmpty ? nil : counts].compactMap { $0 }.joined(separator: ". ")
            block
                .modifier(SpokenStop(label: label, enabled: true))
                .accessibilityIdentifier("session-note-reply")
        } else {
            HistoryNoteReceived()
                .accessibilityIdentifier("session-note-received")
        }
    }

    /// What went with the answer and is not shown as a picture: the images that came without one (an older Mac, or past the
    /// twelve it describes), and the files.
    @ViewBuilder
    private func counts(of question: SessionQuestion) -> some View {
        let unshown = question.images > UInt64(question.pictures.count) ? question.images - UInt64(question.pictures.count) : 0
        let parts = [
            unshown > 0 ? String(localized: "\(Int(unshown)) images") : nil,
            question.files > 0 ? String(localized: "\(Int(question.files)) files") : nil,
        ].compactMap { $0 }
        if !parts.isEmpty {
            Text(verbatim: parts.joined(separator: " · ")).font(.footnote).foregroundStyle(.secondary)
        }
    }

    /// The attachments are the files that are not shown as pictures (HP4): the message's pictures are drawn above.
    @ViewBuilder
    private func extras(_ pictures: HistoryPictures) -> some View {
        let shown = UInt64(pictures.message.count)
        let unshown = exchange.attachments > shown ? exchange.attachments - shown : 0
        let attNotes = exchange.attachmentAnnotations.reduce(0) { acc, group in
            acc + (group.kind == "text" ? group.entries.count : (group.kind == "html" ? group.htmlEntries.count : group.marks.count))
        }
        let totalNotes = Int(exchange.notes) + attNotes
        let parts = [
            unshown > 0 ? String(localized: "\(Int(unshown)) attachments") : nil,
            totalNotes > 0 ? String(localized: "\(totalNotes) annotations") : nil,
        ].compactMap { $0 }
        if !parts.isEmpty {
            Text(verbatim: parts.joined(separator: " · ")).font(.footnote).foregroundStyle(.secondary)
        }
    }

    // MARK: spoken

    /// What VoiceOver reads for the head of the card: when, where, and the message.
    private var headSpoken: String {
        var parts = exchange.isNote ? [String(localized: exchange.noteTitle), header] : [header]
        if !exchange.message.isEmpty {
            parts.append(exchange.markdown ? MarkdownParser.plainText(exchange.message) : exchange.message)
        }
        return parts.joined(separator: ". ")
    }

    /// What VoiceOver reads for a question with its answer.
    private func questionSpoken(_ question: SessionQuestion) -> String {
        let written = question.input.flatMap { $0.isEmpty ? nil : $0 }
        let given = question.selected + (written.map { [$0] } ?? [])
        return question.text + ": " + (given.isEmpty ? String(localized: "Not answered") : given.joined(separator: ", "))
    }

    /// What VoiceOver reads for the card as a whole: when, where, the message, and each question with its answer.
    private var spoken: String {
        ([headSpoken] + exchange.qs.map(questionSpoken)).joined(separator: ". ")
    }
}

/// How a card is read out: one stop, or (with pictures, which are buttons of their own) a container of stops.
private struct CardSpeech: ViewModifier {
    let segmented: Bool
    let label: String
    let expanded: Bool
    let toggle: () -> Void

    func body(content: Content) -> some View {
        if segmented {
            content.accessibilityElement(children: .contain)
        } else {
            content
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(label)
                .accessibilityValue(expanded ? Text("Expanded") : Text("Collapsed"))
                .accessibilityAddTraits(.isButton)
                .accessibilityAction { toggle() }
        }
    }
}

/// A piece of a card that is one spoken stop (when the card is read in pieces).
private struct SpokenStop: ViewModifier {
    let label: String
    let enabled: Bool

    func body(content: Content) -> some View {
        if enabled {
            content.accessibilityElement(children: .ignore).accessibilityLabel(label)
        } else {
            content
        }
    }
}

// MARK: names and times

/// Where an exchange was answered (`SessionExchange.channel`): the name the person knows it by. An id the phone does not
/// know is shown as it is.
enum SessionChannel {
    static func name(_ id: String) -> String {
        switch id {
        case "popup": String(localized: "Desktop popup")
        case "dingding": String(localized: "DingTalk")
        case "feishu": String(localized: "Feishu")
        case "telegram": "Telegram"
        case "slack": "Slack"
        case "ios": "iPhone"
        case "away": String(localized: "Away mode")
        case "mute": String(localized: "Mute mode")
        default: id
        }
    }

    /// The Mac answered by itself: away mode or mute.
    static func isAutomatic(_ id: String) -> Bool { id == "away" || id == "mute" }
}

private enum SessionTime {
    private static let formatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        // "Yesterday, 9:40 PM": the day names are the ones of the language.
        formatter.doesRelativeDateFormatting = true
        return formatter
    }()

    static func label(_ ms: Int64) -> String {
        formatter.string(from: Date(timeIntervalSince1970: Double(ms) / 1000))
    }
}

// MARK: floating

/// "Back to the current request", while the page is more than a screen above it.
struct SessionReturnCapsule: View {
    let history: RequestHistory

    var body: some View {
        ZStack {
            if history.farAbove {
                Button { history.returnToCurrent() } label: {
                    Label("Back to current request", systemImage: "arrow.down")
                        .font(.subheadline.weight(.semibold))
                        .padding(.horizontal, 14)
                        .padding(.vertical, 9)
                }
                .buttonStyle(.plain)
                .background(.regularMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(Color.secondary.opacity(0.25)))
                .shadow(color: .black.opacity(0.12), radius: 5, y: 1)
                .padding(.bottom, 12)
                .transition(.move(edge: .bottom).combined(with: .opacity))
                .accessibilityIdentifier("session-return")
            }
        }
        .animation(.easeOut(duration: 0.2), value: history.farAbove)
    }
}

/// What the pull is doing, for the UI tests (mock runs only): the header is UIKit inside the scroll view, which they do not
/// reliably see.
struct SessionPullStateProbe: View {
    let history: RequestHistory

    var body: some View {
        if AppEnvironment.current?.mock != nil {
            Color.clear
                .frame(width: 2, height: 2)
                .accessibilityElement()
                .accessibilityIdentifier("session-pull-state")
                .accessibilityLabel(history.pullState)
                .allowsHitTesting(false)
        }
    }
}

/// The history is being loaded from the menu: the page does not move while it comes in, so this floats over it.
struct SessionLoadingPill: View {
    let history: RequestHistory

    var body: some View {
        ZStack {
            if history.menuLoading {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    ShimmerText("Loading history…").font(.subheadline)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(.regularMaterial, in: Capsule())
                .shadow(color: .black.opacity(0.12), radius: 5, y: 1)
                .padding(.top, 8)
                .transition(.move(edge: .top).combined(with: .opacity))
                .allowsHitTesting(false)
                .accessibilityIdentifier("session-loading")
            }
        }
        .animation(.easeOut(duration: 0.2), value: history.menuLoading)
    }
}
