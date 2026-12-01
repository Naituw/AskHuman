import SwiftUI
import UIKit
import AHCore
import AHProtocol

/// Each composer and its selection bridge belong to the same request for the life of its card.
@MainActor
final class NoteAnnotationHosts {
    private var hosts: [String: AnnotationHost] = [:]
    var presentedEditor: AnnotationHost?

    subscript(id: String) -> AnnotationHost {
        if let host = hosts[id] { return host }
        let host = AnnotationHost()
        hosts[id] = host
        return host
    }

    func keep(_ ids: Set<String>) { hosts = hosts.filter { ids.contains($0.key) } }
}

struct NotePage: View {
    let visit: NoteVisit
    var history: RequestHistory?
    @Environment(AppStore.self) private var store
    @Environment(\.launchOptions) private var launch
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var tracker = ReadingTracker()
    @State private var settledIDs: Set<String> = []
    @State private var focusedCard: String?
    @State private var hosts = NoteAnnotationHosts()
    @State private var listing = false
    @State private var groupedList = false
    @State private var activePicker: RequestTodoPicker?
    private enum WakeTarget { case card(String), page }
    @State private var wake: WakeTarget?
    @State private var swipes = SwipeCoordinator()

    private var cards: [InboxItem] { visit.isEmpty ? [visit.lastReadable] : visit.members }
    private var newest: InboxItem { visit.newest ?? visit.lastReadable }
    private var anchor: InboxItem { visit.anchor ?? visit.lastReadable }
    private var finished: FinishedRequest? { store.endedNotice(for: visit.id) }
    private var ended: Bool { finished != nil }
    private var busy: Bool {
        store.notePageBusy || cards.contains { $0.noteIsSending || store.composer(for: $0)?.isSending == true }
    }

    var body: some View {
        if let composer = store.composer(for: anchor) {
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
                            // The floating bar has no padding above its controls (see `NoteActionBar`), so the page keeps
                            // that gap itself.
                            .padding(.bottom, BottomBar.floats ? 18 : 8)
                            .background(RequestReadingAnchor(name: "request-top"))
                            .background(RequestScrollPosition(id: visit.id, store: store, ready: cards.allSatisfy {
                                settledIDs.contains($0.id) || !awaitsWeb($0)
                            }, intent: history?.thread.intent ?? 0, members: visit.isGroup ? cards.map(\.id) : []))
                            .requestRoom(history)
                    }
                    .background { if let history { ThreadScrollHook(history: history) } }
                }
                .background(Color(.systemGroupedBackground))
                .background(FrameReader(.visible))
                .overlay(alignment: .bottom) { if let history { SessionReturnCapsule(history: history) } }
                .overlay(alignment: .bottom) { if let picker { TodoNoteCapsules(picker: picker) } }
                .environment(swipes)
                .modifier(SwipeScrollLock(coordinator: swipes))
                .scrollDismissesKeyboard(.interactively)
                .actionBar { bar(picker, proxy: proxy) }
                .endedStrip(finished, id: visit.id)
                .endedCue(finished)
                .coordinateSpace(name: FrameReader.space)
                .onPreferenceChange(ReadingKey.self) { tracker.update($0, composer: composer) }
                .onChange(of: picker?.revealSerial) { _, _ in
                    guard let key = picker?.revealKey else { return }
                    Task {
                        try? await Task.sleep(for: .milliseconds(80))
                        withAnimation(.easeInOut(duration: 0.3)) { proxy.scrollTo("todo-\(key)", anchor: .center) }
                    }
                }
                .task(id: anchor.id) {
                    await tracker.begin(composer, awaitingMessage: awaitsWeb(anchor) && !settledIDs.contains(anchor.id),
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
                if let focusedCard, !ids.contains(focusedCard) { self.focusedCard = nil }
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
                    case .page: sendBatch(consented: true)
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

    private func awaitsWeb(_ item: InboxItem) -> Bool {
        guard let ask = item.view?.ask else { return false }
        return (!visit.isGroup || visit.webIDs.contains(item.id)) && MessageCard.drawnByWebPage(ask, launch: launch)
    }

    private func content(_ picker: RequestTodoPicker?) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            if !visit.isGroup, case .failed = newest.state, newest.noteReplyRejection == nil {
                FailedSubmissionNotice(item: newest)
            }
            if store.isEscalated(newest), !ended { EscalationNotice(item: newest) }
            RequestHeader(item: newest, showsDate: !visit.isGroup)
            VStack(alignment: .leading, spacing: 0) {
                VStack(alignment: .leading, spacing: 22) {
                    ForEach(cards) { item in
                        if let ask = item.view?.ask, let composer = store.composer(for: item) {
                            NoteVisitCard(
                                item: item, ask: ask, composer: composer, host: hosts[item.id],
                                grouped: visit.isGroup, expanded: visit.expandedID == item.id,
                                allowsWeb: !visit.isGroup || visit.webIDs.contains(item.id),
                                ended: ended, pageBusy: store.notePageBusy, focusedCard: $focusedCard,
                                receive: { send(item, action: .received) },
                                settled: {
                                    if awaitsWeb(item) { settledIDs.insert(item.id) }
                                    if item.id == anchor.id { tracker.messageSettled() }
                                }
                            )
                            .transition(.opacity)
                        }
                    }
                }
                .animation(reduceMotion ? nil : .easeOut(duration: 0.25), value: cards.map(\.id))
                .padding(.bottom, 16)
                if let picker {
                    TodoAddRow(picker: picker)
                        .disabled(busy || ended)
                        .padding(.bottom, 16)
                        .endedDimming(ended)
                }
            }
        }
    }

    @ViewBuilder
    private func bar(_ picker: RequestTodoPicker?, proxy: ScrollViewProxy) -> some View {
        if let composer = store.composer(for: newest) {
            let plan = store.notePagePlan
            let allows = newest.noteMode != .off && store.noteAllowsAnnotations(newest)
            let count = visit.isGroup ? plan.annotationCount : composer.annotations.count
            let canList = visit.isGroup ? count > 0 : allows
            let connection = store.state.requestConnection(macId: newest.macId)
            if picker?.hasDraft == true && !busy && !ended {
                SendBar(
                    item: newest, composer: composer, moreBelow: false, ended: ended, connection: connection,
                    picker: picker, addsTodo: true, allowsAnnotations: canList, pageAnnotationCount: count,
                    onSend: {}, onAddTodo: {
                        picker?.submitAdd()
                        if picker?.addProblem != nil {
                            withAnimation(.easeInOut(duration: 0.3)) { proxy.scrollTo(TodoAddRow.scrollID, anchor: .center) }
                        }
                    }, onQuickReply: { _ in }, onNext: {}, onAnnotations: showAnnotations, onJump: {}
                )
            } else {
                NoteActionBar(
                    annotationCount: count, uploadProgress: visit.isGroup ? plan.uploadProgress : composer.uploadProgress,
                    isPreparingAttachments: visit.isGroup ? plan.isPreparingAttachments : composer.isPreparingAttachments,
                    isAll: plan.isAll,
                    action: visit.isEmpty ? composer.noteAction(mode: newest.noteMode, allowsAnnotations: allows) : plan.action,
                    allowsAnnotations: canList, busy: busy, ended: ended, connection: connection,
                    onPress: { pressNote(composer, allowsAnnotations: allows) }, onAnnotations: showAnnotations
                )
            }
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
            if let edit = host.editing, let composer = store.composer(for: card) {
                return Editor(edit: edit, composer: composer, host: host)
            }
        }
        return nil
    }

    private func showAnnotations() {
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        focusedCard = nil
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
        guard let composer = store.composer(for: item) else { return }
        Task {
            do { try await store.send(composer, item: item, noteAction: action) }
            catch { store.reportRequestError(error.userMessage, for: visit.id) }
        }
    }

    private func pressNote(_ composer: AnswerComposer, allowsAnnotations: Bool) {
        PageEditing.commit()
        Task { @MainActor in
            await Task.yield()
            if visit.isGroup {
                if store.notePagePlan.needsWakeConsent {
                    wake = .page
                } else {
                    sendBatch(consented: false)
                }
            } else {
                let action = composer.noteAction(mode: newest.noteMode, allowsAnnotations: allowsAnnotations)
                if action == .wake {
                    wake = .card(newest.id)
                } else { send(newest, action: action) }
            }
        }
    }

    private func sendBatch(consented: Bool) {
        Task {
            guard store.noteVisit?.id == visit.id else { return }
            if await store.sendNotePage(wakeConsented: consented) == .needsWake {
                wake = .page
            }
        }
    }
}
