import SwiftUI
import UIKit
import AHCore
import AHProtocol

/// A note opened from the inbox. Its last readable card stays on screen when the request ends.
struct NotePage: View {
    let visit: NoteVisit
    var history: RequestHistory?
    @Environment(AppStore.self) private var store
    @State private var tracker = ReadingTracker()
    @State private var inputReveal = InputRevealTarget()
    @State private var focused: Int?
    @State private var messageReady = false
    @State private var annotations = AnnotationHost()
    @State private var confirmNoteWake = false
    @State private var swipes = SwipeCoordinator()
    @Environment(\.launchOptions) private var launch

    private var item: InboxItem { visit.members.first ?? visit.lastReadable }

    var body: some View {
        if let ask = item.view?.ask, let composer = store.composer(for: item) {
            let picker = store.todoPicker(for: item)
            // Set once the request has ended somewhere else while the page is open (§3.7): a strip says so, the
            // body fades and nothing takes an answer.
            let finished = store.endedNotice(for: item.id)
            let ended = finished != nil
            let busy = composer.isSending || sending
            let addsTodo = picker?.hasDraft == true && !busy && !ended
            let noteMode = item.noteReplyRejection?.mode ?? ask.noteReplyMode
            let noteAllowsAnnotations = noteMode != .off && store.noteAllowsAnnotations(item)
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(spacing: 0) {
                        if let history { SessionThreadView(history: history) }
                        VStack(alignment: .leading, spacing: 16) {
                            if case .failed = item.state, item.noteReplyRejection == nil { FailedSubmissionNotice(item: item) }
                            if store.isEscalated(item), !ended { EscalationNotice(item: item) }
                            RequestHeader(item: item)
                            MessageCard(
                                ask: ask, macId: item.macId,
                                notes: noteAllowsAnnotations && !busy && !ended ? MessageNotes(composer: composer, host: annotations) : nil,
                                onSettled: { tracker.messageSettled(); messageReady = true }
                            )
                            .endedDimming(ended)
                            VStack(spacing: 0) {
                                VStack(alignment: .leading, spacing: 12) {
                                    ReplyEditor(
                                        composer: composer, index: 0, placeholder: String(localized: "Reply to this note"),
                                        focus: $focused, inputReveal: inputReveal
                                    )
                                    .disabled(noteMode == .off || busy || ended)
                                    if item.noteReplyRejection == .unavailable {
                                        Text("This note cannot receive a reply right now.")
                                            .font(.footnote)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                .card()
                                .padding(.bottom, 16)
                                if let picker {
                                    TodoAddRow(picker: picker)
                                        .disabled(busy || ended)
                                        .padding(.bottom, 16)
                                }
                            }
                            .endedDimming(ended)
                        }
                        .readableWidth()
                        .pageMargins()
                        .padding(.top)
                        .padding(.bottom, 8)
                        .background(RequestReadingAnchor(name: "request-top"))
                        .background(RequestScrollPosition(id: item.id, store: store, ready: messageReady || !MessageCard.drawnByWebPage(ask, launch: launch), intent: history?.thread.intent ?? 0))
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
                    if !addsTodo {
                        NoteActionBar(
                            composer: composer, action: composer.noteAction(mode: noteMode, allowsAnnotations: noteAllowsAnnotations),
                            allowsAnnotations: noteAllowsAnnotations, busy: busy, ended: ended,
                            connection: store.state.requestConnection(macId: item.macId),
                            onPress: { pressNote(composer, mode: noteMode, allowsAnnotations: noteAllowsAnnotations) },
                            onAnnotations: showAnnotations
                        )
                    } else {
                        SendBar(
                            item: item, composer: composer, moreBelow: false, ended: ended,
                            connection: store.state.requestConnection(macId: item.macId),
                            picker: picker, addsTodo: addsTodo, allowsAnnotations: noteAllowsAnnotations,
                            // Only the todo and annotation actions are reachable in this bar on a note.
                            onSend: {}, onAddTodo: { addTodo(picker, proxy: proxy) }, onQuickReply: { _ in },
                            onNext: {}, onAnnotations: showAnnotations, onJump: {}
                        )
                    }
                }
                .endedStrip(finished, id: item.id)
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
                    if item.noteReplyRejection == .needsWake { confirmNoteWake = true }
                }
                .alert("Wake the Agent?", isPresented: $confirmNoteWake) {
                    Button("Cancel", role: .cancel) {}
                    Button("Wake and send") {
                        if !ended, noteMode != .off { send(composer, noteAction: .wake) }
                    }
                } message: {
                    Text("Its turn has ended. Sending starts a new one.")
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
                .onChange(of: noteMode) { _, mode in
                    if mode == .off { annotations.editing = nil }
                }
                // The list of notes. A row that leads on (to the editor, or to the passage) is carried out once the sheet is
                // gone, from here: a sheet cannot start another one, nor a scroll, while it is still leaving.
                .sheet(isPresented: Binding(get: { annotations.listing }, set: { annotations.listing = $0 }), onDismiss: { afterTheList() }) {
                    AnnotationListSheet(composer: composer, host: annotations)
                }
            }
        }
    }

    /// The keyboard goes first (the list covers the form, and a text field that keeps the keyboard under it would
    /// bring it back up with it), then the list.
    private func showAnnotations() {
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        focused = nil
        annotations.listing = true
    }

    /// The list of notes is gone. When a row sent the person on, this is where they go.
    private func afterTheList() {
        switch annotations.takeDeparture() {
        case .edit(let id)?:
            annotations.beginEdit(id)
        case .reveal(let id)?:
            Task { await annotations.page?.reveal(id) }
        case nil:
            break
        }
    }

    private var sending: Bool { if case .sending = item.state { true } else { false } }

    private func send(_ composer: AnswerComposer, noteAction: AnswerComposer.NoteAction) {
        Task {
            do {
                try await store.send(composer, item: item, noteAction: noteAction)
            } catch {
                store.reportRequestError(error.userMessage, for: item.id)
            }
        }
    }

    private func pressNote(_ composer: AnswerComposer, mode: NoteReplyMode, allowsAnnotations: Bool) {
        PageEditing.commit()
        Task { @MainActor in
            // The editor publishes its final marked text before the button's action is decided.
            await Task.yield()
            let action = composer.noteAction(mode: mode, allowsAnnotations: allowsAnnotations)
            if action == .wake { confirmNoteWake = true }
            else { send(composer, noteAction: action) }
        }
    }

    private func addTodo(_ picker: RequestTodoPicker?, proxy: ScrollViewProxy) {
        picker?.submitAdd()
        if picker?.addProblem != nil {
            withAnimation(.easeInOut(duration: 0.3)) { proxy.scrollTo(TodoAddRow.scrollID, anchor: .center) }
        }
    }
}
