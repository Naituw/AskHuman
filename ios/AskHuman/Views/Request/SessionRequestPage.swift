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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.launchOptions) private var launch
    @State private var activePicker: RequestTodoPicker?
    @State private var listing = false
    @State private var groupedList = false
    private enum WakeTarget { case card(String), page(RequestPageBatch) }
    @State private var wake: WakeTarget?

    private var cards: [InboxItem] { visit.isEmpty ? [visit.lastReadable] : visit.members }
    private var newest: InboxItem { visit.newest ?? visit.lastReadable }
    private var anchor: InboxItem { visit.anchor ?? visit.lastReadable }
    private var isNotePage: Bool { newest.id != visit.questionID }
    private var finished: FinishedRequest? { store.endedNotice(for: visit.id) }
    private var ended: Bool { finished != nil }
    private var busy: Bool {
        (isNotePage && store.notePageBusy) || cards.contains { $0.noteIsSending || store.composer(for: $0)!.isSending }
    }

    var body: some View {
        let composer = store.composer(for: anchor)!
        let preferredPicker = store.todoPicker(for: newest)
        let picker = activePicker ?? preferredPicker
        ScrollViewReader { proxy in
            ScrollView {
                VStack(spacing: 0) {
                    if let history { SessionThreadView(history: history) }
                    content(picker)
                        .readableWidth()
                        .pageMargins()
                        .padding(.top)
                        // The floating note footer leaves its tap gap in the scroll content, even during Add.
                        .padding(.bottom, isNotePage && BottomBar.floats ? 18 : 8)
                        .background(RequestReadingAnchor(name: "request-top"))
                        .background(RequestScrollPosition(
                            id: visit.id, store: store, ready: cards.allSatisfy { settledIDs.contains($0.id) || !awaitsWeb($0) },
                            intent: history?.thread.intent ?? 0, members: visit.isGroup ? cards.map(\.id) : []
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
            .actionBar { bar(picker, proxy: proxy) }
            .endedStrip(finished, id: visit.id)
            .endedCue(finished)
            .coordinateSpace(name: FrameReader.space)
            .onPreferenceChange(ReadingKey.self) { tracker.update($0, composer: composer) }
            // A todo that was just added is shown: the list scrolls to it, once its row is there.
            .onChange(of: picker?.revealSerial) { _, _ in
                guard let key = picker?.revealKey else { return }
                Task {
                    try? await Task.sleep(for: .milliseconds(80))
                    withAnimation(.easeInOut(duration: 0.3)) { proxy.scrollTo("todo-\(key)", anchor: .center) }
                }
            }
            .task(id: anchor.id) {
                // A new note anchor may have settled while the reader was on an earlier member.
                await tracker.begin(composer, awaitingMessage: awaitsWeb(anchor) && (!isNotePage || !settledIDs.contains(anchor.id)),
                                    patience: .seconds(launch.webTimeout + 1))
            }
        }
        .onChange(of: preferredPicker.map(ObjectIdentifier.init), initial: true) { _, _ in
            bindPicker(preferredPicker)
        }
        .onAppear { picker?.setOnScreen(true) }
        .onDisappear { picker?.clearTransient(); picker?.setOnScreen(false) }
        .task(id: picker.map(ObjectIdentifier.init)) { await picker?.load() }
        .onChange(of: cards.map(\.id)) { _, ids in
            hosts.keep(Set(ids))
            settledIDs.formIntersection(ids)
            if let focused, !ids.contains(focused.requestID) { self.focused = nil }
        }
        .onChange(of: newest.state) { _, state in
            if case .failed(_, Wire.todoGone) = state { picker?.reload() }
            if !visit.isGroup, !store.notePageBusy, wake == nil, newest.noteReplyRejection == .needsWake {
                wake = .card(newest.id)
            }
        }
        .alert("Wake the Agent?", isPresented: Binding(get: { wake != nil }, set: { if !$0 { wake = nil } }), presenting: wake) { target in
            Button("Cancel", role: .cancel) {}
            Button("Wake and send") {
                switch target {
                case .page(let batch): Task { await sendBatch(batch, consented: true) }
                case .card(let id):
                    if !ended, let item = store.item(id: id), item.noteMode != .off { send(item, action: .wake) }
                }
            }
        } message: { _ in
            Text("Its turn has ended. Sending starts a new one.")
        }
        .sheet(item: Binding(get: { editor }, set: { if $0 == nil { editor?.host.editing = nil } }), onDismiss: {
            hosts.presentedEditor?.closed()
            hosts.presentedEditor = nil
        }) { route in
            AnnotationEditorSheet(edit: route.edit, composer: route.composer, host: route.host, showsSendHint: !visit.isGroup)
                .onAppear { hosts.presentedEditor = route.host }
        }
        .sheet(isPresented: $listing, onDismiss: afterTheList) {
            if groupedList || visit.isGroup {
                GroupAnnotationListSheet(cards: visit.members, hosts: hosts) { listing = false }
            } else {
                let host = hosts[newest.id]
                AnnotationListSheet(composer: composer, host: host)
                    .onAppear { host.listing = true }
                    .onChange(of: host.listing) { _, up in if !up { listing = false } }
            }
        }
    }

    /// A todo belongs to the project. Keep its editor mounted and hand its draft to the newest
    /// card's picker when a member arrives or departs.
    private func bindPicker(_ next: RequestTodoPicker?) {
        guard activePicker !== next else { return }
        if let old = activePicker {
            if old.isAdding, let next {
                next.beginAdd()
                next.addText = old.addText
                next.addFocusChanged(old.addFocused)
                old.addFocusChanged(false)
                old.discardDraft()
            }
            old.clearTransient()
            old.setOnScreen(false)
        }
        next?.setOnScreen(true)
        activePicker = next
    }

    private func allowsWeb(_ item: InboxItem) -> Bool { !visit.isGroup || visit.webIDs.contains(item.id) }

    private func awaitsWeb(_ item: InboxItem) -> Bool {
        allowsWeb(item) && MessageCard.drawnByWebPage(item.view!.ask!, launch: launch)
    }

    private func content(_ picker: RequestTodoPicker?) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            if isNotePage {
                if !visit.isGroup, case .failed = newest.state, newest.noteReplyRejection == nil {
                    FailedSubmissionNotice(item: newest)
                }
                if store.isEscalated(newest), !ended { EscalationNotice(item: newest) }
                RequestHeader(item: newest, showsDate: !visit.isGroup)
            }
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 22) {
                    ForEach(cards) { item in
                        card(item)
                    }
                }
                .animation(reduceMotion ? nil : .easeOut(duration: 0.25), value: cards.map(\.id))
                .padding(.bottom, isNotePage ? 16 : 0)
                if isNotePage, let picker {
                    TodoAddRow(picker: picker)
                        .disabled(busy || ended)
                        .padding(.bottom, 16)
                        .endedDimming(ended)
                }
            }
        }
    }

    @ViewBuilder
    private func card(_ item: InboxItem) -> some View {
        let ask = item.view!.ask!
        let composer = store.composer(for: item)!
        let host = hosts[item.id]
        if item.id == visit.questionID {
            QuestionRequestCard(
                item: item, ask: ask, composer: composer, picker: store.todoPicker(for: item), escalated: store.isEscalated(item),
                ended: ended, disabled: busy || ended, landing: landing, focus: focus(for: item.id),
                inputTarget: { inputs.target(RequestInput(requestID: item.id, subquestion: $0)) },
                annotations: host, onSettled: { settled(item) }
            )
        } else {
            NoteVisitCard(
                item: item, ask: ask, composer: composer, host: host,
                grouped: visit.isGroup, expanded: visit.expandedID == item.id, allowsWeb: allowsWeb(item),
                ended: ended, pageBusy: store.notePageBusy, focus: focus(for: item.id),
                receive: { send(item, action: .received) }, settled: { settled(item) }
            )
            .transition(.opacity)
        }
    }

    private func settled(_ item: InboxItem) {
        if awaitsWeb(item) { settledIDs.insert(item.id) }
        if item.id == anchor.id { tracker.messageSettled() }
    }

    @ViewBuilder
    private func bar(_ picker: RequestTodoPicker?, proxy: ScrollViewProxy) -> some View {
        let composer = store.composer(for: newest)!
        let connection = store.state.requestConnection(macId: newest.macId)
        let addsTodo = picker?.hasDraft == true && !busy && !ended
        // The departing route still draws its own footer after the store has selected a neighboring visit.
        let plan = NotePagePlan(members: visit.notes, composer: store.composer(for:), allowsAnnotations: store.noteAllowsAnnotations)
        let allows = !isNotePage || (newest.noteMode != .off && store.noteAllowsAnnotations(newest))
        let count = visit.isGroup ? plan.annotationCount : composer.annotations.count
        let canList = visit.isGroup ? count > 0 : allows
        if isNotePage, !addsTodo {
            NoteActionBar(
                annotationCount: count, uploadProgress: visit.isGroup ? plan.uploadProgress : composer.uploadProgress,
                isPreparingAttachments: visit.isGroup ? plan.isPreparingAttachments : composer.isPreparingAttachments,
                isAll: plan.isAll,
                action: visit.isEmpty ? composer.noteAction(mode: newest.noteMode, allowsAnnotations: allows) : plan.action,
                allowsAnnotations: canList, busy: busy, ended: ended, connection: connection,
                onPress: { pressNote(composer, allowsAnnotations: allows) }, onAnnotations: showAnnotations
            )
        } else {
            SendBar(
                item: newest, composer: composer, moreBelow: !isNotePage && tracker.moreBelow, ended: ended, connection: connection,
                picker: picker, addsTodo: addsTodo, allowsAnnotations: canList, pageAnnotationCount: count,
                onSend: { send(composer) }, onAddTodo: { addTodo(picker, proxy: proxy) },
                onQuickReply: { reply in send(composer, quickReply: reply) }, onNext: { next(composer, proxy: proxy) },
                onAnnotations: showAnnotations, onJump: { jumpToMissing(composer, proxy: proxy) }
            )
        }
    }

    private struct Editor: Identifiable {
        let edit: AnnotationEdit
        let composer: AnswerComposer
        let host: AnnotationHost
        var id: UUID { edit.id }
    }

    private var editor: Editor? {
        for card in cards {
            let host = hosts[card.id]
            if let edit = host.editing {
                return Editor(edit: edit, composer: store.composer(for: card)!, host: host)
            }
        }
        return nil
    }

    private func showAnnotations() {
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        focused = nil
        groupedList = visit.isGroup
        listing = true
    }

    private func afterTheList() {
        for card in cards {
            let host = hosts[card.id]
            host.listing = false
            switch host.takeDeparture() {
            case .edit(let id)?: host.beginEdit(id)
            case .reveal(let id)?: Task { await host.page?.reveal(id) }
            case nil: break
            }
        }
    }

    private func send(_ item: InboxItem, action: AnswerComposer.NoteAction) {
        let composer = store.composer(for: item)!
        Task {
            do { try await store.send(composer, item: item, noteAction: action) }
            catch { store.reportRequestError(error.userMessage, for: visit.id) }
        }
    }

    private func pressNote(_ composer: AnswerComposer, allowsAnnotations: Bool) {
        PageEditing.commit()
        let batch = visit.isGroup ? store.captureRequestPage(visit) : nil
        Task { @MainActor in
            await Task.yield()
            if let batch {
                await sendBatch(batch, consented: false)
            } else {
                let action = composer.noteAction(mode: newest.noteMode, allowsAnnotations: allowsAnnotations)
                if action == .wake {
                    wake = .card(newest.id)
                } else { send(newest, action: action) }
            }
        }
    }

    private func sendBatch(_ batch: RequestPageBatch, consented: Bool) async {
        if await store.sendPage(batch, wakeConsented: consented) == .needsWake {
            wake = .page(batch)
        }
    }

    /// ReplyEditor clears its binding only while it owns the focused index.
    private func focus(for requestID: String) -> Binding<Int?> {
        Binding {
            focused.flatMap { $0.requestID == requestID ? $0.subquestion : nil }
        } set: { index in
            focused = index.map { RequestInput(requestID: requestID, subquestion: $0) }
            // Even an empty, focused note keeps its reply slot when a sibling arrives.
            if index != nil, visit.key != nil { store.openNoteSlot(requestID) }
        }
    }

    private func send(_ composer: AnswerComposer, quickReply: String? = nil) {
        Task {
            do {
                try await store.send(composer, item: newest, quickReply: quickReply)
            } catch {
                store.reportRequestError(error.userMessage, for: newest.id)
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
        let typing = focus(for: newest.id).wrappedValue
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
        let destination = RequestInput(requestID: newest.id, subquestion: question)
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
