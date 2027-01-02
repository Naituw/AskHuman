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
    let cancelFailures: [RequestPageCancelResult.Failure]
    @Environment(AppStore.self) private var store
    @State private var scrollCommands = RequestScrollCommands()
    @State private var tracker = ReadingTracker()
    /// The question "Next" last led to, which flashes once it has arrived.
    @State private var landing = Landing()
    /// The input of each question, to hand the keyboard from one to the next (`carryTheKeyboard`).
    @State private var inputs = InputTargets()
    @State private var addInput = InputRevealTarget()
    /// The request and sub-question whose native editor has the keyboard.
    @State private var focused: RequestInput?
    @State private var settledIDs: Set<String> = []
    /// The writing of notes on the message that this page shares with its web page (docs/specs/message-annotations.md).
    @State private var hosts = RequestAnnotationHosts()
    /// Which row of a todo list is swiped open, and whether the page may scroll (`SwipeActionRow`).
    @State private var swipes = SwipeCoordinator()
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.launchOptions) private var launch
    @State private var listing = false
    @State private var groupedList = false
    private enum WakeTarget { case card(String), page(RequestPageBatch) }
    @State private var wake: WakeTarget?
    @State private var stopped: (id: String, reason: String)?

    private var cards: [InboxItem] { visit.isEmpty ? [visit.lastReadable] : visit.members }
    private var representative: InboxItem { cards.last! }
    // Keep the failed card and its retry in the same layout when the rest of a note group settles.
    private var failedGroupRemainder: Bool {
        guard visit.isLast, visit.admittedIDs.count > 1, visit.questionID == nil,
              case .failed = representative.state else { return false }
        return true
    }
    private var groupedNotes: Bool { visit.isGroup || failedGroupRemainder }
    private var question: InboxItem? { cards.last(where: { !$0.view!.ask!.isNote }) }
    private var finished: FinishedRequest? { store.endedNotice(for: visit.id) }
    private var ended: Bool { finished != nil }
    private var busy: Bool {
        store.isSubmittingPage(visit.id) || cards.contains { item in
            (item.view!.ask!.isNote && store.notePageBusy) || item.noteIsSending || store.composer(for: item)!.isSending
        }
    }

    var body: some View {
        let owner = representative
        let composer = store.composer(for: owner)!
        let preferredPicker = store.todoPicker(for: owner)
        let sections = annotationSections
        let sectionCount = sections.reduce(0) { $0 + $1.composer.totalAnnotationCount }
        let ids = cards.map(\.id)
        let grants = Set(cards.filter(awaitsWeb).map(\.id))
        let layout = ReadingLayout(members: ids, grants: grants, pending: grants.subtracting(settledIDs))
        let picker = store.projectPicker(for: visit.id) ?? preferredPicker
        let questionSite = question.flatMap { store.todoPicker(for: $0) }.flatMap { $0.isVisible ? $0 : nil }
        let site = questionSite ?? picker
        let questionEditorSite = picker?.isAdding == true ? questionSite : nil
        scrollBody(
            owner: owner, composer: composer, picker: picker, site: site,
            sectionCount: sectionCount, ids: ids, layout: layout
        )
        .onChange(of: ids, initial: true) { _, _ in store.bindProjectPicker(for: visit.id) }
        .onChange(of: questionEditorSite.map(ObjectIdentifier.init), initial: true) { _, _ in
            questionEditorSite?.isExpanded = true
        }
        .onChange(of: store.projectDrafts(for: visit).first { $0.picker.canWrite }?.owner) { _, _ in
            store.bindProjectPicker(for: visit.id)
        }
        .onChange(of: picker?.isAdding) { _, editing in
            if editing == false { store.bindProjectPicker(for: visit.id) }
        }
        .onDisappear { store.leaveProjectPicker(for: visit.id) }
        .task(id: preferredPicker.map(ObjectIdentifier.init)) { await preferredPicker?.load() }
        .task { await tracker.begin() }
        // A page that never says it is laid out is not waited for for ever (spec ios-web-markdown W13).
        .task(id: layout.pending) {
            guard !layout.pending.isEmpty else { return }
            try? await Task.sleep(for: .seconds(launch.webTimeout + 1))
            guard !Task.isCancelled else { return }
            settledIDs.formUnion(layout.pending)
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { scrollCommands.refreshVisibility() }
        }
        .onChange(of: store.markEditor == nil) { _, closed in
            if closed { scrollCommands.refreshVisibility() }
        }
        .onChange(of: cards.map(\.id)) { _, ids in
            hosts.keep(Set(ids))
            if let focused, !ids.contains(focused.requestID) { self.focused = nil }
        }
        .onChange(of: visit) { oldVisit, newVisit in
            revealUnseenNoteIfQuestionLeft(from: oldVisit, to: newVisit)
        }
        .onChange(of: grants) { _, live in settledIDs.formIntersection(live) }
        .onChange(of: owner.state) { _, state in
            if case .failed(_, Wire.todoGone) = state { preferredPicker?.reload() }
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
        .sheet(item: Binding(get: { editor }, set: { if $0 == nil { editor?.host.editing = nil } }), onDismiss: dismissAnnotationEditor) { route in
            AnnotationEditorSheet(edit: route.edit, composer: route.composer, host: route.host, showsSendHint: !visit.isGroup)
                .coversFind()
                .onAppear { hosts.presentedEditor = route.host }
        }
        .sheet(isPresented: $listing, onDismiss: afterTheList) {
            if groupedList || visit.isGroup {
                GroupAnnotationListSheet(sections: sections, total: sectionCount) { listing = false }
                    .coversFind()
                    .onAppear { groupedList = true }
            } else {
                let host = hosts[owner.id]
                AnnotationListSheet(composer: composer, host: host)
                    .coversFind()
                    .onAppear { host.listing = true }
                    .onChange(of: host.listing) { _, up in if !up { listing = false } }
            }
        }
    }

    private func scrollBody(
        owner: InboxItem, composer: AnswerComposer, picker: RequestTodoPicker?, site: RequestTodoPicker?,
        sectionCount: Int, ids: [String], layout: ReadingLayout
    ) -> some View {
        ScrollView {
            VStack(spacing: 0) {
                if let history { SessionThreadView(history: history) }
                content(picker)
                    .readableWidth()
                    .pageMargins()
                    .padding(.top)
                    // Floating action bars keep zero top padding so `safeAreaBar` does not steal taps above buttons;
                    // leave that 10 pt breathing room at the foot of the scroll content instead.
                    .padding(.bottom, BottomBar.floats ? 18 : 8)
                    .background(RequestReadingAnchor(name: "request-top"))
                    .background(RequestScrollPosition(
                        id: visit.id, store: store, ready: layout.pending.isEmpty,
                        pendingWebIDs: layout.pending,
                        intent: history?.thread.intent ?? 0, members: ids,
                        onUserScrollAway: { tracker.clearAnchor() }
                    ))
                    .transformPreference(ReadingKey.self) { $0.layout = layout }
                    .requestRoom(history)
            }
            .modifier(ProjectAddEditor(picker: picker, site: site, disabled: ended || busy, ended: ended, reveal: addInput, add: { addTodo(revealProblem: false) }))
            .background(InboxDropTarget(.page))
            .background { if let history { ThreadScrollHook(history: history) } }
        }
        .background(Color(.systemGroupedBackground))
        // A background stays between the bars, so its frame is the part of the screen the form is seen in.
        .background(FrameReader(.visible))
        .overlay(alignment: .top) {
            let unseenAbove = (question != nil && !ended && history?.menuLoading != true) ? visit.unseenAboveNoteIDs : []
            UnseenNotesAboveCapsule(count: unseenAbove.count) {
                guard let first = unseenAbove.first else { return }
                scrollCommands.revealNote(first, isFirstCard: first == cards.first?.id, animated: !reduceMotion)
            }
        }
        .overlay(alignment: .bottom) { if let history { SessionReturnCapsule(history: history) } }
        // What the todo list says of a write: "Completed … · Undo", a refusal.
        .overlay(alignment: .bottom) { if let site { TodoNoteCapsules(picker: site) } }
        .environment(swipes)
        .modifier(SwipeScrollLock(coordinator: swipes))
        .scrollDismissesKeyboard(.interactively)
        .actionBar { bar(owner, picker: picker, sectionCount: sectionCount) }
        .endedStrip(finished, id: visit.id)
        .endedCue(finished)
        .coordinateSpace(name: FrameReader.space)
        .onPreferenceChange(ReadingKey.self) { reading in
            guard reading.layout == layout else { return }
            tracker.update(reading, owner: owner.id, composer: composer, ready: layout.pending.isEmpty)
        }
        .onChange(of: composer.editSerial) { _, _ in
            if let q = composer.lastEditedQuestion {
                tracker.setAnchor(owner: owner.id, question: q)
            }
        }
        .onChange(of: composer.answeredQuestions) { _, _ in
            tracker.refreshNavigation()
        }
        .onChange(of: focused) { _, active in
            if let active {
                tracker.setFocused(owner: active.requestID, question: active.subquestion)
            } else {
                tracker.setFocused(owner: owner.id, question: nil)
            }
        }
        .environment(\.requestScrollCommands, scrollCommands)
    }

    private func revealUnseenNoteIfQuestionLeft(from oldVisit: NoteVisit, to newVisit: NoteVisit) {
        guard oldVisit.question != nil, newVisit.question == nil,
              focused == nil,
              store.projectPicker(for: visit.id)?.addFocused != true,
              history?.farAbove != true,
              !oldVisit.unseenAboveNoteIDs.isEmpty,
              let firstUnseen = newVisit.notes.first(where: { !newVisit.isNoteSeen($0.id) }) else { return }
        let isFirst = firstUnseen.id == newVisit.members.first?.id
        DispatchQueue.main.async {
            scrollCommands.revealNote(firstUnseen.id, isFirstCard: isFirst, animated: !reduceMotion)
        }
    }

    private func dismissAnnotationEditor() {
        hosts.presentedEditor?.closed()
        hosts.presentedEditor = nil
        scrollCommands.refreshVisibility()
    }

    private func allowsWeb(_ item: InboxItem) -> Bool {
        visit.isEmpty ? visit.lastReadableHadWeb : visit.webIDs.contains(item.id)
    }

    private var annotationSections: [RequestAnnotationSection] {
        visit.members.compactMap { item in
            let ask = item.view!.ask!
            let allows = ask.isNote ? item.noteMode != .off && store.noteAllowsAnnotations(item) : ask.annotatable
            let composer = store.composer(for: item)!
            guard allows, composer.totalAnnotationCount > 0 else { return nil }
            return RequestAnnotationSection(item: item, composer: composer, host: hosts[item.id])
        }
    }

    private func awaitsWeb(_ item: InboxItem) -> Bool {
        allowsWeb(item) && MessageCard.drawnByWebPage(item.view!.ask!, launch: launch)
    }

    /// A card arrives with a fade where it stands and leaves at once. The cards' layout is never animated, so a change of
    /// members moves the other cards in one layout pass, the same pass in which `RequestScrollPosition` puts the reader back.
    /// An animated layout would disagree with the restored offset on every frame in between.
    private var cardTransition: AnyTransition {
        reduceMotion ? .identity : .asymmetric(insertion: .opacity.animation(.easeOut(duration: 0.25)), removal: .identity)
    }

    private func content(_ picker: RequestTodoPicker?) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            if representative.view!.ask!.isNote {
                if !groupedNotes, case .failed = representative.state, representative.noteReplyRejection == nil {
                    FailedSubmissionNotice(item: representative)
                }
                if store.isEscalated(representative), !ended { EscalationNotice(item: representative) }
                RequestHeader(item: representative, showsDate: !groupedNotes)
            } else if visit.isGroup {
                RequestHeader(item: representative, showsDate: false)
            }
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 22) {
                    ForEach(cards) { item in
                        card(item)
                            .environment(\.attachmentRequestID, item.id)
                            .background(RequestReadingAnchor(owner: item.id, name: item.id))
                            .onChange(of: item.state) { old, _ in
                                if case .failed = old, stopped?.id == item.id { stopped = nil }
                            }
                        if let picker, item.id == visit.notes.last?.id, usesNoteSite(picker) {
                            TodoAddRow(picker: picker)
                        }
                    }
                }
                .padding(.bottom, representative.view!.ask!.isNote ? 16 : 0)
                if let picker, representative.view!.ask!.isNote || (visit.notes.isEmpty && usesNoteSite(picker)) {
                    TodoAddRow(picker: picker)
                        .disabled(busy || ended)
                        .padding(.bottom, 16)
                        .endedDimming(ended)
                }
            }
        }
    }

    private func usesNoteSite(_ picker: RequestTodoPicker?) -> Bool {
        guard let picker, picker.isAdding, let question else { return false }
        return store.todoPicker(for: question)?.isVisible != true
    }

    @ViewBuilder
    private func card(_ item: InboxItem) -> some View {
        let ask = item.view!.ask!
        let composer = store.composer(for: item)!
        let host = hosts[item.id]
        if !ask.isNote {
            QuestionRequestCard(
                item: item, ask: ask, composer: composer, picker: store.todoPicker(for: item),
                grouped: visit.isGroup, failure: failure(for: item), allowsWeb: allowsWeb(item), escalated: store.isEscalated(item),
                ended: ended, disabled: busy || ended, landing: landing, focus: focus(for: item.id),
                inputTarget: { inputs.target(RequestInput(requestID: item.id, subquestion: $0)) },
                annotations: host, onSettled: { settled(item) }
            )
            .todoLinks(macId: item.macId, refs: item.view?.refs ?? [])
            .agentLinks(macId: item.macId, refs: item.view?.refs ?? [])
            .transition(cardTransition)
        } else {
            NoteVisitCard(
                item: item, ask: ask, composer: composer, host: host,
                grouped: groupedNotes, escalated: question != nil && store.isEscalated(item),
                expanded: visit.expandedID == item.id, allowsWeb: allowsWeb(item),
                ended: ended, pageBusy: store.notePageBusy,
                failure: failure(for: item), cancelFailed: cancelFailures.contains { $0.id == item.id }, focus: noteFocus(for: item.id),
                receive: { send(item, action: .received) }, settled: { settled(item) }
            )
            .todoLinks(macId: item.macId, refs: item.view?.refs ?? [])
            .agentLinks(macId: item.macId, refs: item.view?.refs ?? [])
            .transition(cardTransition)
            .onChange(of: item.noteReplyRejection) { _, rejection in
                if rejection == .needsWake, visit.isLast, !store.notePageBusy, wake == nil {
                    wake = .card(item.id)
                }
            }
        }
    }

    private func failure(for item: InboxItem) -> String? {
        if let failure = cancelFailures.first(where: { $0.id == item.id }) {
            switch failure.reason {
            case NoteReplyRejection.needsWake.rawValue: return String(localized: "The device asked to wake the agent.")
            case NoteReplyRejection.unavailable.rawValue:
                // The note card already shows the current refusal beside its editor.
                return item.noteReplyRejection == .unavailable ? nil : String(localized: "This note cannot receive a reply right now.")
            default: return text(for: failure.reason)
            }
        }
        if question != nil, item.view!.ask!.isNote,
           store.composer(for: item)!.noteAction(mode: item.noteMode, allowsAnnotations: store.noteAllowsAnnotations(item)) == .wake {
            return String(localized: "Sending this reply would wake the agent.")
        }
        let reason: String?
        if visit.isGroup, question != nil, case .failed(_, let why) = item.state {
            reason = why
        } else {
            reason = stopped.flatMap { $0.id == item.id ? $0.reason : nil }
        }
        switch reason {
        case Wire.todoGone, NoteReplyRejection.needsWake.rawValue, NoteReplyRejection.unavailable.rawValue: return nil
        default: return reason.map(text(for:))
        }
    }

    /// The words for a failure the app knows itself (the engine's reasons are English constants for logs and tests);
    /// a reason the Mac gave is shown as it came.
    private func text(for reason: String) -> String {
        switch reason {
        case "timeout": String(localized: "The device did not answer in time.")
        case "not sent": String(localized: "The message was not sent.")
        case BackendError.macOffline.localizedDescription: BackendError.macOffline.userMessage
        default: reason
        }
    }

    private func settled(_ item: InboxItem) {
        if awaitsWeb(item) { settledIDs.insert(item.id) }
    }

    @ViewBuilder
    private func bar(_ owner: InboxItem, picker: RequestTodoPicker?, sectionCount: Int) -> some View {
        let composer = store.composer(for: owner)!
        let connection = store.requestConnection(macId: owner.macId)
        let mode = store.primaryMode(for: visit, picker: picker, busy: busy, ended: ended)
        // The departing route still draws its own footer after the store has selected a neighboring visit.
        let plan = NotePagePlan(members: visit.notes, composer: store.composer(for:), allowsAnnotations: store.noteAllowsAnnotations)
        let allows = !composer.ask.isNote || (owner.noteMode != .off && store.noteAllowsAnnotations(owner))
        let count = visit.isGroup ? sectionCount : composer.totalAnnotationCount
        let canList = visit.isGroup ? count > 0 : allows
        if composer.ask.isNote, mode != .addTodo {
            NoteActionBar(
                annotationCount: count, uploadProgress: visit.isGroup ? plan.uploadProgress : composer.uploadProgress,
                isPreparingAttachments: visit.isGroup ? plan.isPreparingAttachments : composer.isPreparingAttachments,
                finishesReply: mode == .finishReply, isAll: plan.isAll || failedGroupRemainder,
                action: visit.isEmpty ? composer.noteAction(mode: owner.noteMode, allowsAnnotations: allows) : plan.action,
                allowsAnnotations: canList, busy: busy, ended: ended, connection: connection,
                onPress: primaryAction, onAnnotations: showAnnotations
            )
        } else {
            SendBar(
                item: owner, composer: composer, showsSend: showsSend(for: composer), ended: ended, connection: connection,
                picker: picker, mode: mode, allowsAnnotations: canList, pageBusy: busy,
                uploadProgress: plan.uploadProgress ?? composer.uploadProgress,
                allowsSend: { intent in
                    if !composer.ask.isNote, visit.isGroup {
                        return !ended && store.pageSendBlock(store.captureRequestPage(visit, intent: intent)) == nil
                    }
                    if case .preset = intent, composer.quickReplyTargets == 0 { return false }
                    return composer.canSend && !ended && connection == .ready && !owner.noteIsSending
                }, pageAnnotationCount: count,
                onPrimary: primaryAction, onDiscardTodo: {
                    addInput.textView?.unmarkText()
                    if let writer = store.projectPicker(for: visit.id) { store.discardProjectDraft(writer) }
                },
                onQuickReply: { reply in
                    guard let current = store.noteVisit(for: visit.id)?.question else { return }
                    send(store.composer(for: current)!, item: current, quickReply: reply)
                },
                onAnnotations: showAnnotations, onJump: { jumpToMissing(composer, owner: owner.id) }
            )
        }
    }

    private struct Editor: Identifiable {
        struct ID: Hashable {
            let owner: String
            let edit: UUID
        }
        let owner: String
        let edit: AnnotationEdit
        let composer: AnswerComposer
        let host: AnnotationHost
        var id: ID { ID(owner: owner, edit: edit.id) }
    }

    private var editor: Editor? {
        for card in cards {
            let host = hosts[card.id]
            if let edit = host.editing {
                return Editor(owner: card.id, edit: edit, composer: store.composer(for: card)!, host: host)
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
        scrollCommands.refreshVisibility()
        for card in visit.members {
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
            catch { store.reportRequestError(error.userMessage, for: store.requestPageErrorOwner(for: visit.id)) }
        }
    }

    private func pressNote(_ owner: InboxItem, composer: AnswerComposer, allowsAnnotations: Bool) {
        PageEditing.commit()
        guard let current = store.noteVisit(for: visit.id) else { return }
        let batch = current.isGroup ? store.captureRequestPage(current) : nil
        Task { @MainActor in
            await Task.yield()
            if let batch {
                await sendBatch(batch, consented: false)
            } else {
                let action = composer.noteAction(mode: owner.noteMode, allowsAnnotations: allowsAnnotations)
                if action == .wake {
                    wake = .card(owner.id)
                } else { send(owner, action: action) }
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
        }
    }

    private func noteFocus(for requestID: String) -> Binding<Int?> {
        let scoped = focus(for: requestID)
        return Binding { scoped.wrappedValue } set: { index in
            scoped.wrappedValue = index
            store.noteReplyFocusChanged(requestID, focused: index != nil)
        }
    }

    private func send(_ composer: AnswerComposer, item: InboxItem, quickReply: String? = nil) {
        guard let current = store.noteVisit(for: visit.id),
              store.primaryMode(for: current, picker: store.projectPicker(for: current.id), busy: busy, ended: ended) == .ordinary else { return }
        PageEditing.commit()
        stopped = nil
        let submit = store.captureSend(composer, item: item, quickReply: quickReply)
        Task {
            do {
                if case .stopped(let id, let reason) = try await submit() {
                    stopped = (id, reason)
                }
            } catch {
                store.reportRequestError(error.userMessage, for: item.id)
            }
        }
    }

    /// Single source of truth for whether the bottom-right primary button acts as "Send" vs "Next"
    /// (shared by `SendBar` rendering and `primaryAction()` so label and action never diverge).
    private func showsSend(for composer: AnswerComposer) -> Bool {
        composer.ask.isNote || composer.questionCount <= 1 || composer.directive != nil || tracker.showsSend
    }

    private func primaryAction() {
        guard let current = store.noteVisit(for: visit.id), let owner = current.newest, !store.isSubmittingPage(current.id) else { return }
        switch store.primaryMode(for: current, picker: store.projectPicker(for: current.id), busy: busy, ended: ended) {
        case .finishReply:
            PageEditing.resign()
            store.collapseNoteSlot()
            focused = nil
            return
        case .addTodo:
            addTodo(revealProblem: true)
            return
        case .ordinary: break
        }
        let form = store.composer(for: owner)!
        if form.ask.isNote {
            pressNote(owner, composer: form, allowsAnnotations: owner.noteMode != .off && store.noteAllowsAnnotations(owner))
        } else if showsSend(for: form) {
            send(form, item: owner)
        } else {
            next(form, owner: owner.id)
        }
    }

    private func addTodo(revealProblem: Bool) {
        guard let writer = store.projectPicker(for: visit.id) else { return }
        let questionList = store.noteVisit(for: visit.id)?.question.flatMap { store.todoPicker(for: $0) }
            .flatMap { $0.isVisible ? $0 : nil }
        let previous = questionList?.revealSerial
        let clear = writer.draftClearSerial
        // UIKit commits a marked range to its current binding before another draft occupies the field.
        addInput.textView?.unmarkText()
        writer.submitAdd(to: questionList)
        if writer.draftClearSerial != clear { store.projectDraftDidEnd(in: visit.id) }
        if revealProblem, writer.addProblem != nil {
            scrollCommands.centerTodo(TodoAddRow.scrollID)
        } else if let questionList, questionList.revealSerial != previous {
            scrollCommands.centerTodo(questionList.revealKey!)
        }
    }

    /// "Next" (spec `ios-answer-flow.md` F1–F7, F12–F13).
    ///
    /// Uses the unified current-question anchor (keyboard focus, last edited question, or last
    /// "Next" landing) so it strictly advances past what the user just worked on to the next
    /// unanswered question (skipping already-answered ones) and aligns each target to the top below
    /// the navigation bar. Only falls back to viewport position when no anchor is active (fresh open
    /// or after deliberate manual scrolling).
    private func next(_ composer: AnswerComposer, owner: String) {
        // A second press while the keyboard is still being taken away would work out the same step twice.
        guard !tracker.advancing else { return }
        scrollCommands.userMoved()
        tracker.advancing = true
        let typing = focus(for: owner).wrappedValue
        let startAnchor = typing ?? tracker.anchor(for: owner)
        Task {
            defer { tracker.advancing = false }
            if let typing,
               let nextIndex = QuestionNavigator.nextUnanswered(
                   after: typing,
                   count: composer.questionCount,
                   answered: composer.answeredQuestions
               ),
               composer.isTextOnly(nextIndex),
               carryTheKeyboard(to: nextIndex, owner: owner) {
                tracker.setAnchor(owner: owner, question: nextIndex)
                return
            }
            await putTheKeyboardAway()
            guard let viewport = tracker.viewport() else { return }
            let answered = composer.answeredQuestions
            let target: QuestionNavigator.Target?
            if let startAnchor {
                target = QuestionNavigator.next(
                    after: startAnchor,
                    in: viewport,
                    count: composer.questionCount,
                    answered: answered,
                    hasReachedEnd: false
                )
            } else {
                target = QuestionNavigator.next(
                    in: viewport,
                    count: composer.questionCount,
                    answered: answered,
                    hasReachedEnd: false
                )
            }
            guard let target else { return }
            tracker.setAnchor(owner: owner, question: target.question)
            go(to: target, owner: owner)
        }
    }

    /// Moves the keyboard to the input of the question that comes next and keeps it up: the page slides to
    /// the caret as it follows it when a field is tapped, and the card flashes like any other landing.
    /// `false` when the input cannot take it, and the keyboard is where it was.
    ///
    /// UIKit hands the keyboard over (`InlineTextView.takeTheKeyboard`) rather than this setting `focused`
    /// for SwiftUI to make the two inputs resign and become in its update pass: the nested layout of a resign
    /// in there undoes the other input's `becomeFirstResponder`, and the keyboard stays with nothing typing into it.
    private func carryTheKeyboard(to question: Int, owner: String) -> Bool {
        let destination = RequestInput(requestID: owner, subquestion: question)
        guard inputs.target(destination).textView?.takeTheKeyboard() == true else { return false }
        landing.flash(question)
        return true
    }

    /// Leads to the first question of a select-only form that still has no selection (what "Send"
    /// is waiting for).
    private func jumpToMissing(_ composer: AnswerComposer, owner: String) {
        scrollCommands.userMoved()
        Task {
            await putTheKeyboardAway()
            guard let question = composer.firstWithoutSelection else { return }
            tracker.setAnchor(owner: owner, question: question)
            if let viewport = tracker.viewport(), let target = QuestionNavigator.reveal(question, in: viewport) {
                go(to: target, owner: owner)
            } else {
                landing.flash(question)
            }
        }
    }

    private func go(to target: QuestionNavigator.Target, owner: String) {
        if target.anchor != .stay { scrollCommands.go(to: target, owner: owner) }
        if target.flash { landing.flash(target.question) }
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

/// Floating top pill shown when unseen notes sit above the viewport on a mixed request page.
private struct UnseenNotesAboveCapsule: View {
    let count: Int
    let action: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack {
            if count > 0 {
                Button(action: action) {
                    HStack(spacing: 6) {
                        Image(systemName: "arrow.up")
                            .font(.footnote.weight(.bold))
                            .foregroundStyle(NoteAppearance.ink)
                            .accessibilityHidden(true)
                        Text("\(count) unread notes above")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                            .multilineTextAlignment(.center)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .frame(minHeight: 44)
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .modifier(UnseenNotesCapsuleChrome())
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .transition(reduceMotion ? .opacity : .move(edge: .top).combined(with: .opacity))
                .accessibilityIdentifier("unseen-notes-above-pill")
            }
        }
        .animation(reduceMotion ? .easeOut(duration: 0.15) : .spring(duration: 0.3, bounce: 0.2), value: count > 0)
    }
}

private struct UnseenNotesCapsuleChrome: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26, *) {
            content
                .glassEffect(.regular.interactive(), in: .capsule)
        } else {
            content
                .background(.regularMaterial, in: Capsule())
                .overlay(Capsule().strokeBorder(NoteAppearance.ink.opacity(0.28)))
                .shadow(color: .black.opacity(0.12), radius: 5, y: 1)
        }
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
