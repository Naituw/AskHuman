import SwiftUI
import UIKit
import AHCore
import AHProtocol
import AHStore

/// The question the last "Next" led to. The card flashes when it is told again (`token` counts).
struct Landing: Equatable {
    private(set) var question: Int?
    private(set) var token = 0

    mutating func flash(_ question: Int) {
        self.question = question
        token += 1
    }
}

// MARK: reading progress

/// The cards and web bodies participating in one layout pass.
struct ReadingLayout: Equatable {
    let members: [String]
    let grants: Set<String>
    let pending: Set<String>
}

/// What the form measured in the coordinate space of the scrolling screen.
struct Reading: Equatable {
    var layout: ReadingLayout?
    /// The frame of every question card.
    var cards: [Int: CGRect] = [:]
    /// The part of the scrolling screen that can be seen: from under the navigation bar down to the top of
    /// the bottom bar, which the keyboard moves up when it is there.
    var visible: CGRect?
}

struct ReadingKey: PreferenceKey {
    static var defaultValue = Reading()

    static func reduce(value: inout Reading, nextValue: () -> Reading) {
        let next = nextValue()
        if let layout = next.layout { value.layout = layout }
        value.cards.merge(next.cards) { $1 }
        if let visible = next.visible { value.visible = visible }
    }
}

struct FrameReader: View {
    static let space = "answer-scroll"

    enum Part {
        case card(Int)
        case visible
    }

    let part: Part

    init(_ part: Part) { self.part = part }

    var body: some View {
        GeometryReader { proxy in
            Color.clear.preference(key: ReadingKey.self, value: reading(proxy))
        }
    }

    private func reading(_ proxy: GeometryProxy) -> Reading {
        switch part {
        case .card(let index):
            return Reading(cards: [index: proxy.frame(in: .named(FrameReader.space))])
        case .visible:
            return Reading(visible: proxy.frame(in: .named(FrameReader.space)))
        }
    }
}

/// Marks the questions that were on screen, and knows where the screen is. Almost all of it is kept
/// out of observation on purpose: its numbers change on every frame of a scroll and must not make the
/// screen render again. Only what the bar shows is observed, and it is only written when it changes.
@MainActor
@Observable
final class ReadingTracker {
    /// Whether the single bottom-right primary button should offer "Send" instead of "Next"
    /// (spec `ios-answer-flow.md` F5/F6). Dynamically reverts to `false` when the user scrolls
    /// back up to earlier questions so tapping the primary button never accidentally sends.
    private(set) var showsSend = false

    @ObservationIgnored private var latest = Reading()
    @ObservationIgnored private var live = false
    @ObservationIgnored private var ready = false
    @ObservationIgnored private var composer: AnswerComposer?
    @ObservationIgnored private var ownerID: String?
    @ObservationIgnored private var questionCount = 0
    /// Current question anchor for "Next", scoped by request ID (spec `ios-answer-flow.md` F1).
    @ObservationIgnored private var currentAnchor: (owner: String, question: Int)?
    /// Currently focused text input, scoped by request ID.
    @ObservationIgnored private var focusedQuestion: (owner: String, question: Int)?

    /// A "Next" is under way and has not led anywhere yet, so that a second press does not start another.
    @ObservationIgnored var advancing = false

    /// The first layout passes are not trusted (the bars may not have their final size yet): the
    /// questions on screen are counted a moment after the page appeared.
    func begin() async {
        live = false
        try? await Task.sleep(for: .milliseconds(150))
        guard !Task.isCancelled else { return }
        live = true
        markSeen()
    }

    /// Records the question the user just interacted with or landed on via "Next".
    func setAnchor(owner: String, question: Int) {
        currentAnchor = (owner, question)
        refreshNavigation()
    }

    /// Updates which question currently has keyboard focus (if any).
    func setFocused(owner: String, question: Int?) {
        if let question {
            focusedQuestion = (owner, question)
            currentAnchor = (owner, question)
        } else if focusedQuestion?.owner == owner {
            focusedQuestion = nil
        }
        refreshNavigation()
    }

    /// Clears the navigation anchor when the user deliberately scrolls away.
    func clearAnchor() {
        guard currentAnchor != nil else { return }
        currentAnchor = nil
        refreshNavigation()
    }

    func anchor(for owner: String) -> Int? {
        guard let currentAnchor, currentAnchor.owner == owner else { return nil }
        return currentAnchor.question
    }

    /// A sample carries the membership of the layout that produced its frames, and `ready` says that every
    /// web body in it has been laid out: until then the cards below it look like they are on screen while it is
    /// one line tall, and nothing is counted.
    func update(_ reading: Reading, owner: String, composer: AnswerComposer, ready: Bool) {
        latest = reading
        self.ownerID = owner
        self.composer = composer
        self.ready = ready
        questionCount = composer.questionCount
        markSeen()
        refreshNavigation()
    }

    func refreshNavigation() {
        guard questionCount > 1 else {
            if !showsSend { showsSend = true }
            return
        }
        let activeAnchor = ownerID.flatMap { anchor(for: $0) }
        let answered = composer?.answeredQuestions ?? []
        let lastIndex = questionCount - 1
        let lastFocused = ownerID != nil && focusedQuestion?.owner == ownerID && focusedQuestion?.question == lastIndex
        let lastReady = answered.contains(lastIndex) || lastFocused
        let send = viewport().map {
            QuestionNavigator.showsSend(
                in: $0,
                count: questionCount,
                anchor: activeAnchor,
                answered: answered,
                lastReady: lastReady
            )
        } ?? (
            activeAnchor.map {
                QuestionNavigator.nextUnanswered(after: $0, count: questionCount, answered: answered) == nil
                    && ($0 < lastIndex || lastReady)
            } ?? (answered.count == questionCount)
        )
        if send != showsSend { showsSend = send }
    }

    /// What the screen shows of the questions right now; `nil` before anything was measured.
    func viewport() -> QuestionNavigator.Viewport? {
        guard let visible = latest.visible else { return nil }
        return QuestionNavigator.Viewport(cards: latest.cards, top: visible.minY, bottom: visible.maxY)
    }

    /// Waits until the visible part of the screen has grown from `bottom` (the keyboard went and the bar
    /// came down) and stopped changing, or until `timeout`: a screen whose layout is not final is no
    /// ground to work out a scroll on. A few frames, in practice.
    func settle(from bottom: CGFloat?, timeout: Duration) async {
        let deadline = ContinuousClock.now + timeout
        var previous: CGRect?
        var steady = 0
        while ContinuousClock.now < deadline, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(16))
            guard let visible = latest.visible else { continue }
            let grown = bottom.map { visible.maxY > $0 + 1 } ?? true
            steady = grown && visible == previous ? steady + 1 : 0
            previous = visible
            if steady >= 2 { return }
        }
    }

    /// A question counts as seen once its bottom is within `bottomTolerance` of the bottom bar,
    /// whether it is still on screen or already scrolled past (spec `multi-question-vertical.md` V1,
    /// `ios-answer-flow.md` F5).
    private func markSeen() {
        guard live, ready, let composer, let visible = latest.visible else { return }
        for (index, frame) in latest.cards where frame.maxY <= visible.maxY + QuestionNavigator.bottomTolerance {
            composer.markSeen(index)
        }
    }
}

// MARK: message

struct MessageCard: View {
    let ask: AskView
    let macId: String
    /// Where notes on the message are kept and written; used when the Mac takes notes for this request.
    let notes: MessageNotes?
    var inlineAssets: [InlineAssetRef] = []
    var showsNoteChip = true
    var allowsWeb = true
    var allowsAttachmentAnnotations = false
    /// The message has been laid out (see `WebMarkdownView`); said at once when it needs no page.
    var onSettled: () -> Void = {}

    /// What the card shows of the message: its text, trimmed; for a request that is only a question, the question
    /// (`AskView.isDirectAsk`: it is drawn here like a message, so that it can take notes like one).
    private static func text(of ask: AskView) -> String {
        ask.messageAreaText
    }

    /// Whether a web page draws the message, whose height is then known only once the page said so.
    static func drawnByWebPage(_ ask: AskView, launch: LaunchOptions) -> Bool {
        launch.webMarkdown && ask.hasMarkdownBody
    }

    var body: some View {
        let text = Self.text(of: ask)
        if ask.isNote || !text.isEmpty || !ask.message.files.isEmpty {
            VStack(alignment: .leading, spacing: 12) {
                if ask.isNote && showsNoteChip {
                    Chip(text: ask.noteMessageLabel, systemImage: ask.noteSymbol, tint: ask.noteInk, fill: ask.noteChipFill)
                }
                if !text.isEmpty {
                    if ask.isMarkdown {
                        Group {
                            if allowsWeb {
                                WebMarkdownView(text: text, onSettled: onSettled, notes: notes)
                            } else {
                                MarkdownView(text: text)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                        }
                        .inlineFiles(
                            macId: macId, refs: inlineAssets,
                            composer: allowsAttachmentAnnotations ? notes?.composer : nil
                        )
                    } else {
                        FindableText(text: text).font(.body).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                if !ask.message.files.isEmpty {
                    AssetList(
                        macId: macId, assets: ask.message.files,
                        composer: notes?.composer, allowsAnnotations: allowsAttachmentAnnotations
                    )
                }
            }
            .card(tint: ask.isNote ? ask.noteTint : nil)
            .environment(\.allowsAttachmentLinks, true)
        }
    }
}

// MARK: reply editor

struct ReplyEditor: View {
    let composer: AnswerComposer
    let index: Int
    let placeholder: String
    var focus: Binding<Int?>
    let inputReveal: InputRevealTarget
    var groupedReply = false
    var allowsAttachmentAnnotations = false
    var attachmentBridge: CaretAttachmentBridge?
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        CaretTextView(
            placeholder: placeholder,
            text: Binding(get: { composer.answers[index].text }, set: { composer.setText($0, question: index) }),
            focused: Binding(get: { focus.wrappedValue == index }, set: { active in
                if active { focus.wrappedValue = index }
                else if focus.wrappedValue == index { focus.wrappedValue = nil }
            }),
            lines: 1...10, identifier: "answer-text-\(index)", revealTarget: inputReveal,
            groupedReply: groupedReply,
            markedReply: composer.ask.isNote ? Binding(get: { composer.replyHasMarkedText }, set: { composer.replyHasMarkedText = $0 }) : nil,
            attachmentBridge: attachmentBridge
        )
        .contentShape(Rectangle())
        .simultaneousGesture(TapGesture().onEnded { if enabled { focus.wrappedValue = index } })
        .padding(10)
        .background(Color(.tertiarySystemFill), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .background(InputRevealAnchor(target: inputReveal, part: .editor))
        ReplyAttachmentBar(
            composer: composer, question: index, revealTarget: inputReveal,
            allowsAnnotations: allowsAttachmentAnnotations
        )
    }
}

// MARK: options

/// One option of a question: a target the width of the card that turns on or off in a single frame.
/// Choosing should feel firm. The press shows at once (darker, a touch smaller, nothing fades), the
/// new state replaces the old one with no cross-fade, and a tick of haptic confirms it. (It used to be
/// a plain button whose choice faded in over about a third of a second, which felt soft.)
struct OptionRow: View {
    let text: String
    let recommended: Bool
    /// Marks a project todo mixed among question options (What's next / Stop) with a trailing chip.
    let showTodoBadge: Bool
    let claimedBy: String?
    let attachments: Int
    let discussion: Int
    let single: Bool
    let selected: Bool
    /// A todo the phone just added that the Mac has not confirmed yet: it cannot be picked until it has.
    let sending: Bool
    let action: () -> Void

    init(
        option: OptionView, listsTodoQueue: Bool = false, single: Bool, selected: Bool,
        action: @escaping () -> Void
    ) {
        text = option.displayText(listsTodoQueue: listsTodoQueue)
        recommended = option.recommended
        showTodoBadge = listsTodoQueue && option.todo
        claimedBy = nil
        attachments = 0
        discussion = 0
        self.single = single
        self.selected = selected
        sending = false
        self.action = action
    }

    /// A todo of the project's queue, listed like an option (docs/specs/special-replies.md D28/D29).
    init(
        todo: TodoItem, showTodoBadge: Bool = false, single: Bool, selected: Bool, sending: Bool = false,
        action: @escaping () -> Void
    ) {
        text = todo.text
        recommended = false
        self.showTodoBadge = showTodoBadge
        claimedBy = todo.claimedBy
        attachments = Int(todo.att)
        discussion = Int(todo.thread)
        self.single = single
        self.selected = selected
        self.sending = sending
        self.action = action
    }

    /// Nonbreaking spaces keep both counts together when the end of the title wraps.
    private var counts: Text? {
        guard attachments > 0 || discussion > 0 else { return nil }
        let files = Text("\(Image(systemName: "paperclip"))\u{a0}\(attachments)")
        let notes = Text("\(Image(systemName: "text.bubble"))\u{a0}\(discussion)")
        let pair = Text("\(files)\u{a0}\u{a0}\(notes)")
        let label = attachments == 0 ? notes : discussion == 0 ? files : pair
        return label.font(.caption).foregroundStyle(.secondary)
    }

    private var spokenTitle: String {
        var parts = [text]
        if attachments > 0 { parts.append(String(localized: "Attachments: \(attachments)")) }
        if discussion > 0 { parts.append(String(localized: "Discussion entries: \(discussion)")) }
        return parts.joined(separator: ", ")
    }

    /// Counts the presses, so that a tick is felt once per press: a single-choice form changes two
    /// rows when the choice moves, and each of them reacting to its own change would tick twice.
    @State private var presses = 0
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Only there on a page whose rows can be swiped (a todo's row is).
    @Environment(SwipeCoordinator.self) private var swipes: SwipeCoordinator?

    var body: some View {
        Button {
            // A finger that swiped the row sideways and lifted on it did not pick it.
            guard swipes?.swallowsTap != true else { return }
            presses += 1
            action()
        } label: {
            HStack(alignment: .top, spacing: 12) {
                OptionMark(single: single, selected: selected, pops: !reduceMotion)
                FindableText(text: text, suffix: counts)
                    .accessibilityLabel(Text(verbatim: spokenTitle))
                    .font(.body)
                    .foregroundStyle(sending ? .secondary : .primary)
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if sending || recommended || showTodoBadge || claimedBy != nil {
                    HStack(spacing: 6) {
                        if sending {
                            ProgressView().controlSize(.small)
                        }
                        if recommended {
                            Chip(text: "Recommended", systemImage: "star.fill", tint: .orange)
                        }
                        if let claimedBy {
                            TodoClaimChip(by: claimedBy)
                        } else if showTodoBadge {
                            Chip(text: "TODO", tint: .orange)
                        }
                    }
                    .environment(\.chipContentMinHeight, Chip.agentSize)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(OptionRowStyle(selected: selected))
        .sensoryFeedback(.selection, trigger: presses)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The look of an option row, chosen or not, pressed or not.
private struct OptionRowStyle: ButtonStyle {
    let selected: Bool
    /// A row that is being swiped sideways is not being pressed, however long the finger has been on it.
    @Environment(SwipeCoordinator.self) private var swipes: SwipeCoordinator?

    private let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)

    func makeBody(configuration: Configuration) -> some View {
        let pressed = configuration.isPressed && swipes?.isSwiping != true
        configuration.label
            .background(shape.fill(fill(pressed: pressed)))
            .overlay(shape.strokeBorder(selected ? Color.accentColor : Color.clear, lineWidth: 2))
            .scaleEffect(pressed ? 0.985 : 1)
            // Only the press is animated, and quickly. The outer `transaction` clears whatever animation
            // an update brings along, so that choosing (or clearing) is one frame; this `animation`
            // sits inside it and sets the press's own.
            .animation(.easeOut(duration: 0.08), value: pressed)
            .transaction { $0.animation = nil }
    }

    private func fill(pressed: Bool) -> Color {
        if selected { return Color.accentColor.opacity(pressed ? 0.24 : 0.14) }
        return Color(pressed ? .secondarySystemFill : .tertiarySystemFill)
    }
}

/// The radio circle or the check box in front of an option. Drawn, not an SF Symbol swapped for
/// another, so that nothing cross-fades; the filled part pops in with a short spring.
private struct OptionMark: View {
    let single: Bool
    let selected: Bool
    let pops: Bool

    @ScaledMetric(relativeTo: .body) private var size: CGFloat = 22

    var body: some View {
        ZStack {
            if single {
                Circle()
                    .strokeBorder(selected ? Color.accentColor : Color(.tertiaryLabel), lineWidth: 1.5)
                Circle()
                    .fill(Color.accentColor)
                    .padding(size * 0.25)
                    .modifier(Pop(on: selected, animated: pops))
            } else {
                RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
                    .strokeBorder(selected ? Color.accentColor : Color(.tertiaryLabel), lineWidth: 1.5)
                RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
                    .fill(Color.accentColor)
                    .modifier(Pop(on: selected, animated: pops))
                Image(systemName: "checkmark")
                    .font(.system(size: size * 0.52, weight: .heavy))
                    .foregroundStyle(.white)
                    .modifier(Pop(on: selected, animated: pops))
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// Shows its content the moment `on` turns true (growing to size with a short spring) and hides it the
/// moment it turns false. The opacity is not animated.
private struct Pop: ViewModifier {
    let on: Bool
    let animated: Bool

    func body(content: Content) -> some View {
        content
            .scaleEffect(on ? 1 : 0.5)
            .animation(animated ? .spring(response: 0.22, dampingFraction: 0.6) : nil, value: on)
            .opacity(on ? 1 : 0)
    }
}

// MARK: send bar

struct SendBar: View {
    let item: InboxItem
    let composer: AnswerComposer
    /// Whether the single primary button currently acts as "Send" rather than "Next".
    let showsSend: Bool
    let ended: Bool
    let connection: RequestConnection
    let picker: RequestTodoPicker?
    let mode: RequestPagePrimaryMode
    private var addsTodo: Bool { mode == .addTodo }
    let allowsAnnotations: Bool
    let pageBusy: Bool
    let uploadProgress: Double?
    let allowsSend: (RequestPageIntent) -> Bool
    var pageAnnotationCount: Int?
    private var annotationCount: Int { pageAnnotationCount ?? composer.totalAnnotationCount }
    let onPrimary: () -> Void
    let onDiscardTodo: () -> Void
    /// A quick reply of the bar menu: sends the form with it.
    let onQuickReply: (String) -> Void
    /// The round "Annotations" button: opens the list of the notes written on the message.
    let onAnnotations: () -> Void
    let onJump: () -> Void

    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(AppStore.self) private var store
    @State private var confirmDiscard = false

    /// At the accessibility text sizes the buttons go under the text: side by side they would leave
    /// the words a few letters of width.
    private var stacked: Bool { typeSize.isAccessibilitySize }

    var body: some View {
        VStack(spacing: 8) {
            // The floating bar shows the upload inside the count chip, with the text it belongs to.
            if !BottomBar.floats, let progress = uploadProgress {
                ProgressView(value: progress).progressViewStyle(.linear)
            }
            GlassGroup(spacing: 8) {
                VStack(alignment: .leading, spacing: 10) {
                    // On the floating bar the hint is a chip of its own above the row. In the row it would
                    // make the count chip two or three lines tall, and the buttons beside it a different
                    // height from it; this way the row keeps one height whatever the hint says.
                    if BottomBar.floats, let hint { hintView(hint, chip: true) }
                    // What the user armed from the menu: it goes with the answer, and the cross takes it back. Not
                    // there at all while nothing is armed: an empty view would still add the stack's spacing.
                    if composer.directive != nil { DirectivePanel(composer: composer) }
                    controls
                }
            }
            .annotationBadge(count: annotationCount, dimmed: !allowsAnnotations)
        }
        .pageMargins()
        // Keep zero top padding on floating bars so `safeAreaBar` does not steal taps above buttons;
        // the breathing room belongs to the scroll content above (`SessionRequestPage`).
        .padding(.top, BottomBar.floats ? 0 : 10)
        .padding(.bottom, 10)
        .classicBarBacking()
        .animation(.snappy(duration: 0.25), value: showsSend)
        .animation(.snappy(duration: 0.25), value: annotationCount == 0)
        .animation(.snappy(duration: 0.25), value: composer.directive?.kind)
        .animation(.snappy(duration: 0.25), value: mode)
        // Inline confirmation dialogs hide the cancel button; an alert keeps both choices visible.
        .alert("Discard this todo?", isPresented: $confirmDiscard) {
            Button("Discard todo", role: .destructive, action: onDiscardTodo)
            Button("Keep editing", role: .cancel) {}
        }
        // Once the question is over (sent, or answered elsewhere) there is nothing left to arm: the panel goes, and with
        // it the keyboard of its note.
        .onChange(of: ended) { _, nowEnded in
            if nowEnded { composer.directive = nil }
        }
    }

    /// The count and the buttons.
    ///
    /// On the floating bar `CountAndButtons` lays them out: side by side while there is room for both, at the height of the
    /// tallest of them with each taking all of it (so that the chip and the capsules beside it are one height), and the
    /// count above the buttons when there is not. The classic bar does the same with what a plain stack can do: a row while
    /// the count (and the hint under it) and the buttons fit side by side at the width each asks for, and the count above
    /// the buttons when they do not, "Send" taking the rest of the width. (Left to a stack's own division of a width the
    /// count was squeezed to "An-/swered 0/3" on three lines, then to "A", and with the notes' button in the row to nothing.)
    /// The accessibility text sizes always stack them. On the classic bar the buttons keep their own height whatever the
    /// count does.
    @ViewBuilder
    private var controls: some View {
        if BottomBar.floats, !stacked {
            CountAndButtons() {
                if addsTodo { discardButton } else { adaptiveCountChip }
                buttons()
            }
        } else if stacked {
            stackedControls
        } else {
            ViewThatFits(in: .horizontal) {
                classicRow
                stackedControls
            }
        }
    }

    /// The classic bar's row: the count on the left, the buttons on the right, at least 12 pt between them (the least
    /// `CountAndButtons` leaves on the floating bar).
    private var classicRow: some View {
        HStack(spacing: 0) {
            statusBlock
            Spacer(minLength: 12)
            buttons()
                // "Send and go away" is the longest thing the row ever says. It is only chosen when everything fits at the width
                // each part asks for, so nothing is squeezed; the priority keeps it that way for a width that is off by a point.
                .layoutPriority(composer.directive == nil ? 0 : 1)
        }
        .fixedSize(horizontal: false, vertical: true)
        // Resolve the count and buttons in the row's own coordinates. Their centers fall between device pixels, and the
        // pixel they round to must not depend on where the page puts the footer.
        .geometryGroup()
    }

    /// The count above the buttons: what the accessibility text sizes always show, and what the classic bar shows when
    /// the row does not fit. The buttons have the whole width, and "Send" takes what the others leave of it.
    private var stackedControls: some View {
        VStack(alignment: .leading, spacing: 10) {
            statusBlock
            buttons(fillsRow: true)
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    /// The row of buttons: the quick-reply menu, "Annotations", "Next", "Send". On the floating bar `ButtonRow` makes all
    /// but "Send" circles as tall as "Send" (and so as wide), whatever the text size makes that. On the classic bar
    /// `fillsRow` lets "Send" take the width the others leave (above the buttons the count has a row of its own).
    @ViewBuilder
    private func buttons(fillsRow: Bool = false) -> some View {
        if BottomBar.floats {
            ButtonRow { buttonItems(fillsRow: fillsRow) }
        } else {
            HStack(spacing: 12) { buttonItems(fillsRow: fillsRow) }
        }
    }

    /// The buttons themselves, the main one last (`ButtonRow` relies on that).
    @ViewBuilder
    private func buttonItems(fillsRow: Bool) -> some View {
        // Sending waits until the last question was on screen; until then the button leads
        // there. After that "Send" takes the main place, and "Next" stays beside it while there
        // are questions below the screen, as the popup's "Next" does until it reaches the last.
        if !composer.ask.isNote, store.offersDirectives(for: item) {
            DirectiveMenu(composer: composer, disabled: ended || busy || mode != .ordinary, canSend: { allowsSend(.preset($0)) }, onQuickReply: onQuickReply,
                          fillsRow: BottomBar.floats)
        }
        // Only once there is a note, and for as long as there is: notes the message page cannot take any more (it was
        // drawn natively) stay in the answer, and so does the way to them.
        if annotationCount > 0 {
            AnnotationBarButton(count: annotationCount, action: onAnnotations)
                .disabled(ended || sendingState || !allowsAnnotations)
                .transition(.opacity.combined(with: .scale(scale: 0.92)))
        }
        primaryButton(fillsRow: fillsRow)
    }

    /// Set on what sits in the row beside the buttons, to be as tall as the row.
    private var rowFill: CGFloat? { BottomBar.floats && !stacked ? .infinity : nil }

    @ViewBuilder
    private var statusBlock: some View {
        if addsTodo {
            discardButton
        } else if BottomBar.floats {
            countChip
        } else {
            VStack(alignment: .leading, spacing: 2) {
                count
                if let hint { hintView(hint, chip: false) }
            }
        }
    }

    private var discardButton: some View {
        Button {
            confirmDiscard = true
        } label: {
            Text("Discard todo")
                .font(.headline)
                .foregroundStyle(.primary)
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                .frame(maxHeight: rowFill)
        }
        .barSecondaryButton()
        .accessibilityLabel("Discard todo")
        .accessibilityIdentifier("discard-todo-button")
    }

    /// The count of the classic bar and of the accessibility text sizes. The row of the floating bar has
    /// `adaptiveCountChip`, which finds the wording that fits for itself.
    private var count: some View {
        // On the floating bar, an armed instruction makes the button say more ("Send and go away"), and the chip gives
        // up its word to make room for it.
        let compact = BottomBar.floats && composer.directive != nil
        return Group {
            if compact {
                Text(verbatim: "\(composer.answeredCount)/\(composer.questionCount)")
            } else {
                Text("Answered \(composer.answeredCount)/\(composer.questionCount)")
            }
        }
        .font(.subheadline.weight(.medium))
        // Only while an instruction is armed does the count have to give way to the longer button.
        .lineLimit(composer.directive == nil ? nil : 1)
        .minimumScaleFactor(composer.directive == nil ? 1 : 0.8)
        .accessibilityLabel(Text("Answered \(composer.answeredCount)/\(composer.questionCount)"))
        .accessibilityIdentifier("answered-count")
    }

    private var countChip: some View { chip(count) }

    /// The count chip of the side-by-side row (`CountAndButtons`). It says "Answered 1/3" while that fits beside the buttons,
    /// and "1/3" when only that does. Each wording keeps its own size however little room it is offered (`fixedSize`): that
    /// is how the layout can tell that even the short one does not fit, and puts the chip above the buttons.
    private var adaptiveCountChip: some View {
        chip(
            ViewThatFits(in: .horizontal) {
                countText(brief: false)
                countText(brief: true)
            }
        )
    }

    private func countText(brief: Bool) -> some View {
        Group {
            if brief {
                Text(verbatim: "\(composer.answeredCount)/\(composer.questionCount)")
            } else {
                Text("Answered \(composer.answeredCount)/\(composer.questionCount)")
            }
        }
        .font(.subheadline.weight(.medium))
        .lineLimit(1)
        .fixedSize()
        // VoiceOver says the whole of it, whichever wording is on screen.
        .accessibilityLabel(Text("Answered \(composer.answeredCount)/\(composer.questionCount)"))
        .accessibilityIdentifier("answered-count")
    }

    private func chip(_ label: some View) -> some View {
        let uploading = uploadProgress
        return label
            // The progress line is drawn over the bottom of the text, in room kept for it, so that it takes
            // the width of the text and does not widen the chip.
            .padding(.bottom, uploading == nil ? 0 : 10)
            .overlay(alignment: .bottom) {
                if let uploading { ProgressView(value: uploading).progressViewStyle(.linear) }
            }
            .frame(maxWidth: stacked ? .infinity : nil, alignment: .leading)
            .barStatusChip(fillsHeight: !stacked)
    }

    /// "Done" for a reply or "Add todo" for a todo draft, otherwise "Next" while earlier questions
    /// remain ahead and "Send" once on the last question or at the bottom of the page. It is one
    /// button, so that on the glass bar the capsule stays and only the words change.
    private func primaryButton(fillsRow: Bool) -> some View {
        let reached = showsSend
        let label: LocalizedStringKey
        let identifier: String
        let disabled: Bool
        switch mode {
        case .finishReply:
            (label, identifier, disabled) = ("Done", "note-reply-done", false)
        case .addTodo:
            (label, identifier, disabled) = ("Add todo", "add-todo-button", picker?.canWrite != true)
        case .ordinary:
            label = reached ? (busy ? "Sending…" : sendTitle) : "Next question"
            identifier = reached ? "send-button" : "next-button"
            disabled = reached ? !enabled : ended || sendingState
        }
        return Button(action: onPrimary) {
            ZStack {
                if mode != .ordinary {
                    Text(label).font(.headline).lineLimit(1)
                } else if reached {
                    HStack(spacing: 6) {
                        if busy { ProgressView().controlSize(.small).tint(.white) }
                        // "Send and go away" is longer than "Send": it shrinks a little before it would be cut.
                        Text(busy ? "Sending…" : sendTitle)
                            .font(.headline)
                            .lineLimit(1)
                            .minimumScaleFactor(0.7)
                    }
                } else {
                    HStack(spacing: 6) {
                        Text("Next").font(.headline).lineLimit(1)
                        Image(systemName: "chevron.down").font(.footnote.weight(.bold))
                    }
                }
            }
            // On the floating bar `ButtonRow` gives it what the circles leave of the row, as tall as the row.
            .frame(minWidth: 84, maxWidth: stacked || fillsRow || BottomBar.floats ? .infinity : nil, maxHeight: BottomBar.floats ? .infinity : nil)
        }
        .barPrimaryButton()
        .disabled(disabled)
        .accessibilityLabel(label)
        .accessibilityIdentifier(identifier)
    }

    /// What "Send" says: an armed instruction is part of what is sent.
    private var sendTitle: LocalizedStringKey {
        switch composer.directive?.kind {
        case .away: "Send and go away"
        case .mute: "Send and stop"
        case nil: "Send"
        }
    }

    private var sendingState: Bool {
        if case .sending = item.state { return true }
        return false
    }

    private var busy: Bool { pageBusy }

    private var enabled: Bool {
        allowsSend(.answer)
    }

    private var connectionNotice: RequestConnectionNotice? {
        connection.notice(offlineText: "The device is offline. Your draft is kept.", removable: store.canRemoveForNow(item))
    }

    /// Where a hint that is a button leads.
    private enum HintAction { case jump, removeForNow }
    private typealias Hint = (text: LocalizedStringKey, color: Color, action: HintAction?)

    /// A line under the count. One that says what "Send" is waiting for also leads to it, and the one about an
    /// offline Mac to the way out of that: taking the request off the list for now.
    private var hint: Hint? {
        if ended { return ("This request has ended.", .secondary, nil) }
        if let notice = connectionNotice { return (notice.text, notice.color, notice.action == nil ? nil : .removeForNow) }
        if sendingState { return ("Waiting for the origin device to confirm…", .secondary, nil) }
        if !composer.ask.isNote, (showsSend || composer.hasReachedEnd), composer.blockedReason == .needsSelection {
            return ("Choose an option for every question.", .secondary, composer.firstWithoutSelection != nil ? .jump : nil)
        }
        return nil
    }

    /// The hint, as a chip of its own on the floating bar. A hint that leads somewhere is a button, and the
    /// whole chip is what is tapped (its glass is around the button, not in the label: see
    /// `barChipButtonLabel()`).
    @ViewBuilder
    private func hintView(_ hint: Hint, chip: Bool) -> some View {
        let label = HStack(spacing: 3) {
            if !ended, connectionNotice?.progressing == true { ProgressView().controlSize(.mini) }
            Text(hint.text).multilineTextAlignment(.leading)
                .accessibilityIdentifier(!ended && connectionNotice != nil ? "request-connection" : "request-hint")
            if hint.action == .removeForNow, let action = connectionNotice?.action {
                NoticeActionWords(action: action)
            } else if hint.action != nil {
                Image(systemName: "chevron.right").font(.caption2.weight(.bold))
            }
        }
        .font(.caption)
        .foregroundStyle(hint.color)
        if let action = hint.action {
            let perform: () -> Void = action == .jump ? onJump : { store.removalPrompt = store.noteVisit?.id ?? item.id }
            let identifier = action == .jump ? "hint-jump" : "hint-remove"
            if chip {
                Button(action: perform) { label.barChipButtonLabel() }
                    .buttonStyle(.plain)
                    .barChipButtonGlass()
                    .accessibilityIdentifier(identifier)
            } else {
                Button(action: perform) { label }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier(identifier)
            }
        } else if chip {
            label.barStatusChip(compact: true)
        } else {
            label
        }
    }
}

/// The buttons of the floating answer bar: the round ones (the quick-reply menu, "Next") and, last, the main one ("Send").
///
/// All are as tall as the tallest of them, or as the row asks them to be (a count chip that is taller); the round ones are
/// as wide as they are tall, so that they are circles whatever the text size makes the row; the main one has the rest of the
/// width. A stack cannot do that: the width of a circle follows from the height of the row, which a stack learns only after
/// it has divided the width. (Next to "Send" the circles were a different height from it, and "Next" a capsule.)
struct ButtonRow: Layout {
    static let spacing: CGFloat = 12

    private struct Arrangement {
        var height: CGFloat
        var mainWidth: CGFloat
        var size: CGSize
    }

    private func arrangement(_ proposal: ProposedViewSize, _ subviews: Subviews) -> Arrangement {
        guard let main = subviews.last else { return Arrangement(height: 0, mainWidth: 0, size: .zero) }
        let rounds = subviews.dropLast()
        let mainIdeal = main.sizeThatFits(.unspecified)
        // The round ones are at least the size of a glass circle round its glyph (`BottomBar.rowHeight`).
        var height = max(mainIdeal.height, rounds.map { $0.sizeThatFits(.unspecified).height }.max() ?? 0)
        if let asked = proposal.height, asked.isFinite { height = max(height, asked) }
        let roundsWidth = CGFloat(rounds.count) * (height + Self.spacing)
        let mainWidth: CGFloat
        if let offered = proposal.width, offered.isFinite {
            mainWidth = max(offered - roundsWidth, main.sizeThatFits(.zero).width)
        } else {
            mainWidth = mainIdeal.width
        }
        return Arrangement(height: height, mainWidth: mainWidth, size: CGSize(width: roundsWidth + mainWidth, height: height))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrangement(proposal, subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let main = subviews.last else { return }
        let placed = arrangement(ProposedViewSize(width: bounds.width, height: bounds.height), subviews)
        var x = bounds.minX
        for round in subviews.dropLast() {
            round.place(at: CGPoint(x: x, y: bounds.minY), anchor: .topLeading, proposal: ProposedViewSize(width: placed.height, height: placed.height))
            x += placed.height + Self.spacing
        }
        main.place(at: CGPoint(x: x, y: bounds.minY), anchor: .topLeading, proposal: ProposedViewSize(width: placed.mainWidth, height: placed.height))
    }
}

/// The count and the buttons of the floating answer bar: side by side while there is room for both, and the count above the
/// buttons when there is not. The buttons keep their own size either way.
///
/// What this replaces was a plain row in which every block took the height of the tallest. On a narrow screen the count was
/// left a few points of width and wrapped to three or four lines, and the buttons were stretched to that height with it.
///
/// It takes two subviews, in this order: the count chip, which has a short wording of its own for when it is offered little
/// room (so how wide it is depends on the width it is offered), and the row of buttons, which is as wide as it needs to be.
private struct CountAndButtons: Layout {
    /// The least room between the count and the buttons. It is more than the glass container's merge distance (`GlassGroup`
    /// in `SendBar`), so the two shapes never melt into one.
    static let gap: CGFloat = 12
    /// Between the count and the buttons when the count is above them.
    static let stackedSpacing: CGFloat = 10

    /// How the subviews go for a width. Each is placed with the proposal it was measured with (the height aside), so that it
    /// makes the same choices when it is placed as when it was measured: the count's wording depends on the width it is offered.
    private struct Arrangement {
        var sideBySide: Bool
        var countProposal: ProposedViewSize
        var buttonsProposal: ProposedViewSize
        /// The height of the count: where the buttons start when it is above them.
        var countHeight: CGFloat
        var size: CGSize
    }

    private func arrangement(width: CGFloat?, subviews: Subviews) -> Arrangement {
        guard subviews.count == 2 else {
            return Arrangement(sideBySide: true, countProposal: .zero, buttonsProposal: .zero, countHeight: 0, size: .zero)
        }
        let count = subviews[0]
        let buttons = subviews[1]
        // One height for both, as the chip and the capsules of a row have: the taller of the two. (The count is as tall for
        // either wording; it is taller than the buttons while an upload's progress line is in it.)
        let height = max(count.sizeThatFits(.unspecified).height, buttons.sizeThatFits(.unspecified).height)
        // The buttons come first and are never squeezed: the count has what they leave of the width. Their width follows
        // from the height of the row, since the round ones are as wide as they are tall.
        let buttonsSize = buttons.sizeThatFits(ProposedViewSize(width: nil, height: height))
        let room = width.map { max($0 - buttonsSize.width - Self.gap, 0) }
        let countSize = count.sizeThatFits(ProposedViewSize(width: room, height: nil))
        if let width, let room, countSize.width > room + 0.5 {
            // Not even the short wording fits beside the buttons.
            let wide = ProposedViewSize(width: width, height: nil)
            let countAbove = count.sizeThatFits(wide)
            let buttonsBelow = buttons.sizeThatFits(wide)
            return Arrangement(
                sideBySide: false,
                countProposal: wide,
                buttonsProposal: wide,
                countHeight: countAbove.height,
                size: CGSize(width: width, height: countAbove.height + Self.stackedSpacing + buttonsBelow.height)
            )
        }
        return Arrangement(
            sideBySide: true,
            countProposal: ProposedViewSize(width: room, height: height),
            buttonsProposal: ProposedViewSize(width: nil, height: height),
            countHeight: height,
            size: CGSize(width: width ?? countSize.width + Self.gap + buttonsSize.width, height: height)
        )
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrangement(width: proposal.width, subviews: subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 2 else { return }
        let placed = arrangement(width: bounds.width, subviews: subviews)
        subviews[0].place(at: CGPoint(x: bounds.minX, y: bounds.minY), anchor: .topLeading, proposal: placed.countProposal)
        if placed.sideBySide {
            subviews[1].place(at: CGPoint(x: bounds.maxX, y: bounds.minY), anchor: .topTrailing, proposal: placed.buttonsProposal)
        } else {
            let top = bounds.minY + placed.countHeight + Self.stackedSpacing
            subviews[1].place(at: CGPoint(x: bounds.minX, y: top), anchor: .topLeading, proposal: placed.buttonsProposal)
        }
    }
}
