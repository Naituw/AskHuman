import SwiftUI
import UIKit
import AHCore
import AHProtocol

/// The scroll view, reading state, presentations and action bar for the open visit.
///
/// With several questions the bar offers "Next" until the last question has been on screen, and
/// only then "Send", as the Mac popup does: a stray tap cannot send answers that were never read.
/// "Next" itself follows where the screen is (`QuestionNavigator`), never what was looked at before,
/// so that a question that was seen but not answered is not jumped over. A person who is typing is
/// where the keyboard is, though: "Next" continues from that question (spec `ios-answer-flow.md` F4, F12, F13).
struct SessionRequestPage: View {
    let visit: NoteVisit
    /// The earlier exchanges of this session above the form, when the page offers them.
    var history: RequestHistory?
    @Environment(AppStore.self) private var store
    @State private var tracker = ReadingTracker()
    /// The question "Next" last led to, which flashes once it has arrived.
    @State private var landing = Landing()
    /// The input of each question, to hand the keyboard from one to the next (`carryTheKeyboard`).
    @State private var inputs = InputTargets()
    /// The request and sub-question whose native editor has the keyboard.
    @State private var focused: RequestInput?
    @State private var settledIDs: Set<String> = []
    /// The writing of notes on the message that this page shares with its web page (docs/specs/message-annotations.md).
    @State private var hosts = NoteAnnotationHosts()
    /// Which row of a todo list is swiped open, and whether the page may scroll (`SwipeActionRow`).
    @State private var swipes = SwipeCoordinator()
    @Environment(\.launchOptions) private var launch

    private var item: InboxItem { visit.question ?? visit.lastReadable }

    var body: some View {
        let ask = item.view!.ask!
        let composer = store.composer(for: item)!
        let annotations = hosts[item.id]
        let picker = store.todoPicker(for: item)
        // Set once the request has ended somewhere else while the page is open (§3.7): a strip says so, the
        // body fades and nothing takes an answer.
        let finished = store.endedNotice(for: visit.id)
        let ended = finished != nil
        let busy = composer.isSending || sending
        let addsTodo = picker?.hasDraft == true && !busy && !ended
        ScrollViewReader { proxy in
            ScrollView {
                VStack(spacing: 0) {
                    if let history { SessionThreadView(history: history) }
                    VStack(spacing: 0) {
                        ForEach(visit.isEmpty ? [visit.lastReadable] : visit.members) { item in
                            QuestionRequestCard(
                                item: item, ask: ask, composer: composer, picker: picker, escalated: store.isEscalated(item),
                                ended: ended, disabled: busy || ended, landing: landing, focus: focus(for: item.id),
                                inputTarget: { inputs.target(RequestInput(requestID: item.id, subquestion: $0)) },
                                annotations: annotations,
                                onSettled: { tracker.messageSettled(); settledIDs.insert(item.id) }
                            )
                        }
                    }
                    .readableWidth()
                    .pageMargins()
                    .padding(.top)
                    .padding(.bottom, 8)
                    .background(RequestReadingAnchor(name: "request-top"))
                    .background(RequestScrollPosition(
                        id: visit.id, store: store, ready: settledIDs.contains(item.id) || !MessageCard.drawnByWebPage(ask, launch: launch),
                        intent: history?.thread.intent ?? 0
                    ))
                    .requestRoom(history)
                }
                .background { if let history { ThreadScrollHook(history: history) } }
            }
            .background(Color(.systemGroupedBackground))
            // A background stays between the bars, so its frame is the part of the screen the form is seen in.
            .background(FrameReader(.visible))
            .overlay(alignment: .bottom) { if let history { SessionReturnCapsule(history: history) } }
            // What the todo list says of a write: "Completed … · Undo", a refusal.
            .overlay(alignment: .bottom) { if let picker { TodoNoteCapsules(picker: picker) } }
            .environment(swipes)
            .modifier(SwipeScrollLock(coordinator: swipes))
            .scrollDismissesKeyboard(.interactively)
            .actionBar {
                SendBar(
                    item: item, composer: composer, moreBelow: tracker.moreBelow, ended: ended,
                    connection: store.state.requestConnection(macId: item.macId),
                    picker: picker, addsTodo: addsTodo, allowsAnnotations: true,
                    onSend: { send(composer) },
                    onAddTodo: { addTodo(picker, proxy: proxy) },
                    onQuickReply: { reply in send(composer, quickReply: reply) },
                    onNext: { next(composer, proxy: proxy) },
                    onAnnotations: { showAnnotations(annotations) },
                    onJump: { jumpToMissing(composer, proxy: proxy) }
                )
            }
            .endedStrip(finished, id: visit.id)
            .endedCue(finished)
            .coordinateSpace(name: FrameReader.space)
            .onPreferenceChange(ReadingKey.self) { tracker.update($0, composer: composer) }
            // The queue is read each time the page comes up.
            .task(id: item.id) { await picker?.load() }
            // A todo that was just added is shown: the list scrolls to it, once its row is there.
            .onChange(of: picker?.revealSerial) { _, _ in
                guard let key = picker?.revealKey else { return }
                Task {
                    try? await Task.sleep(for: .milliseconds(80))
                    withAnimation(.easeInOut(duration: 0.3)) { proxy.scrollTo("todo-\(key)", anchor: .center) }
                }
            }
            // The queue follows the Mac's comings and goings only while this page is the one on screen.
            .onAppear { picker?.setOnScreen(true) }
            .onDisappear {
                picker?.clearTransient()
                picker?.setOnScreen(false)
            }
            // The Mac refused the answer because a picked todo is gone: the queue is read again (and what
            // is gone is let go of), and the notice says what to do.
            .onChange(of: item.state) { _, state in
                if case .failed(_, Wire.todoGone) = state { picker?.reload() }
            }
            .task(id: item.id) {
                await tracker.begin(
                    composer, awaitingMessage: MessageCard.drawnByWebPage(ask, launch: launch),
                    // The page's own watchdog gives up on it after this long (and the native renderer settles).
                    patience: .seconds(launch.webTimeout + 1)
                )
            }
            // The note being written on a passage of the message (or changed).
            .sheet(item: Binding(get: { annotations.editing }, set: { annotations.editing = $0 }), onDismiss: { annotations.closed() }) { edit in
                AnnotationEditorSheet(edit: edit, composer: composer, host: annotations)
            }
            // The list of notes. A row that leads on (to the editor, or to the passage) is carried out once the sheet is
            // gone, from here: a sheet cannot start another one, nor a scroll, while it is still leaving.
            .sheet(isPresented: Binding(get: { annotations.listing }, set: { annotations.listing = $0 }), onDismiss: { afterTheList(annotations) }) {
                AnnotationListSheet(composer: composer, host: annotations)
            }
        }
    }

    /// The keyboard goes first (the list covers the form, and a text field that keeps the keyboard under it would
    /// bring it back up with it), then the list.
    private func showAnnotations(_ annotations: AnnotationHost) {
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        focused = nil
        annotations.listing = true
    }

    /// The list of notes is gone. When a row sent the person on, this is where they go.
    private func afterTheList(_ annotations: AnnotationHost) {
        switch annotations.takeDeparture() {
        case .edit(let id)?:
            annotations.beginEdit(id)
        case .reveal(let id)?:
            Task { await annotations.page?.reveal(id) }
        case nil:
            break
        }
    }

    /// ReplyEditor clears its binding only while it owns the focused index.
    private func focus(for requestID: String) -> Binding<Int?> {
        Binding {
            focused.flatMap { $0.requestID == requestID ? $0.subquestion : nil }
        } set: { index in
            focused = index.map { RequestInput(requestID: requestID, subquestion: $0) }
        }
    }

    private var sending: Bool { if case .sending = item.state { true } else { false } }

    private func send(_ composer: AnswerComposer, quickReply: String? = nil) {
        Task {
            do {
                try await store.send(composer, item: item, quickReply: quickReply)
            } catch {
                store.reportRequestError(error.userMessage, for: item.id)
            }
        }
    }

    private func addTodo(_ picker: RequestTodoPicker?, proxy: ScrollViewProxy) {
        picker?.submitAdd()
        if picker?.addProblem != nil {
            withAnimation(.easeInOut(duration: 0.3)) { proxy.scrollTo(TodoAddRow.scrollID, anchor: .center) }
        }
    }

    /// "Next". A person who is typing is in the question that has the keyboard, so it leads to the question
    /// after that one, whatever the screen shows (F12); when that is a plain-text question the keyboard moves
    /// to it and stays up (F13). Otherwise it leads to the first question whose bottom is not on screen yet:
    /// all of it when it fits (as the popup's "next" does), else its top, and on the next press its bottom.
    /// Nothing that was seen or answered before matters, only where the screen is now.
    private func next(_ composer: AnswerComposer, proxy: ScrollViewProxy) {
        // A second press while the keyboard is still being taken away would work out the same step twice.
        guard !tracker.advancing else { return }
        tracker.advancing = true
        let typing = focus(for: item.id).wrappedValue
        Task {
            defer { tracker.advancing = false }
            if let typing, typing + 1 < composer.questionCount, composer.isTextOnly(typing + 1),
               carryTheKeyboard(to: typing + 1) {
                return
            }
            await putTheKeyboardAway()
            guard let viewport = tracker.viewport() else { return }
            let target = typing.flatMap { QuestionNavigator.next(after: $0, in: viewport, count: composer.questionCount) }
                ?? QuestionNavigator.next(in: viewport, count: composer.questionCount)
            guard let target else { return }
            go(to: target, proxy: proxy)
        }
    }

    /// Moves the keyboard to the input of the question that comes next and keeps it up: the page slides to
    /// the caret as it follows it when a field is tapped, and the card flashes like any other landing.
    /// `false` when the input cannot take it, and the keyboard is where it was.
    ///
    /// UIKit hands the keyboard over (`InlineTextView.takeTheKeyboard`) rather than this setting `focused`
    /// for SwiftUI to make the two inputs resign and become in its update pass: the nested layout of a resign
    /// in there undoes the other input's `becomeFirstResponder`, and the keyboard stays with nothing typing into it.
    private func carryTheKeyboard(to question: Int) -> Bool {
        let destination = RequestInput(requestID: item.id, subquestion: question)
        guard inputs.target(destination).textView?.takeTheKeyboard() == true else { return false }
        landing.flash(question)
        return true
    }

    /// Leads to the first question of a select-only form that still has no selection (what "Send"
    /// is waiting for).
    private func jumpToMissing(_ composer: AnswerComposer, proxy: ScrollViewProxy) {
        Task {
            await putTheKeyboardAway()
            guard let question = composer.firstWithoutSelection else { return }
            if let viewport = tracker.viewport(), let target = QuestionNavigator.reveal(question, in: viewport) {
                go(to: target, proxy: proxy)
            } else {
                landing.flash(question)
            }
        }
    }

    private func go(to target: QuestionNavigator.Target, proxy: ScrollViewProxy) {
        // A question that is all on screen is only pointed at.
        if target.anchor != .stay {
            withAnimation(.easeInOut(duration: 0.4)) {
                proxy.scrollTo(QuestionRequestCard.cardID(target.question), anchor: target.anchor == .bottom ? .bottom : .top)
            }
        }
        landing.flash(target.question)
    }

    /// The keyboard covers the question that is being led to, and its going changes the room there is: let
    /// it go first, and the scroll is worked out for the screen that is left.
    ///
    /// It is resigned here, from the action of a button, and not by clearing `focused` and leaving it to
    /// `CaretTextView.updateUIView`: a keyboard that goes in the middle of a SwiftUI update leaves the bar and
    /// the scroll area where the keyboard had put them (a blank band under them) until something else makes the
    /// screen lay out again, and the card typed in, which reaches a point or two under the bar then, is taken
    /// for one not reached. Nor is a fixed wait any good: the layout takes the room back in a few frames, the
    /// keyboard itself needs about 0.4 s. So this waits for the layout, not for the clock, and the page is
    /// worked out (and scrolls) while the keyboard is still on its way down.
    private func putTheKeyboardAway() async {
        guard focused != nil else { return }
        let before = tracker.viewport()?.bottom
        let keyboard = KeyboardExit()
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        focused = nil
        // No word of a keyboard going (a hardware keyboard has none on screen): nothing to wait for.
        guard await keyboard.waitForStart(within: .milliseconds(150)) else { return }
        await tracker.settle(from: before, timeout: .milliseconds(500))
    }
}

private struct RequestInput: Hashable {
    let requestID: String
    let subquestion: Int
}

/// The input of every question, kept apart from the cards so that the screen can reach it.
@MainActor
private final class InputTargets {
    private var targets: [RequestInput: InputRevealTarget] = [:]

    func target(_ input: RequestInput) -> InputRevealTarget {
        if let known = targets[input] { return known }
        let target = InputRevealTarget()
        targets[input] = target
        return target
    }
}

/// Notes that a keyboard has started to leave: the notification is what says there is something to wait for.
/// (An observer of this kind goes away with the object, so nothing is removed by hand.)
@MainActor
private final class KeyboardExit {
    private(set) var started = false

    init() {
        NotificationCenter.default.addObserver(
            self, selector: #selector(keyboardWillHide), name: UIResponder.keyboardWillHideNotification, object: nil
        )
    }

    @objc private func keyboardWillHide(_ notification: Notification) { started = true }

    /// Whether the keyboard started to leave within `timeout`.
    func waitForStart(within timeout: Duration) async -> Bool {
        let deadline = ContinuousClock.now + timeout
        while !started, ContinuousClock.now < deadline, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(10))
        }
        return started
    }
}
