import SwiftUI
import UIKit
import AHCore
import AHProtocol

private extension RequestPageDiscardSummary {
    var message: String {
        var actions = [String(localized: "\(questionCount) questions will be cancelled.")]
        if noteCount > 0 { actions.append(String(localized: "\(noteCount) notes will be marked as received.")) }
        let losses = RequestPageDiscardCategory.allCases.compactMap { category -> String? in
            guard let n = counts[category] else { return nil }
            switch category {
            case .noteReplies: return String(localized: "\(n) note replies")
            case .choices: return String(localized: "\(n) selected options")
            case .answerText: return String(localized: "\(n) text answers")
            case .images: return String(localized: "\(n) images")
            case .files: return String(localized: "\(n) discarded files")
            case .savedAnnotations: return String(localized: "\(n) saved annotations")
            case .selectedTodos: return String(localized: "\(n) selected todos")
            case .armedInstruction: return String(localized: "\(n) armed instructions")
            case .instructionNote: return String(localized: "\(n) instruction notes")
            case .addTodoDraft: return String(localized: "\(n) todo drafts")
            }
        }
        if losses.isEmpty { return actions.joined(separator: "\n") }
        return (actions + [String(localized: "Also discard \(losses.formatted(.list(type: .and))).")]).joined(separator: "\n")
    }
}

/// One request page of the inbox stack.
///
/// After a send the next request takes this page's place (`AppStore.advance`): the stack keeps its one
/// page, what it shows changes with `id`, and the new request slides in over the receipt of the old one.
/// The system's own push is not used for that. It needs the sent page kept underneath until the push is
/// over and dropped then, and SwiftUI answers the drop by showing that page's last frame again (the
/// receipt flashes by) and by giving the next request the scroll position of the one before it. Here
/// every request gets a page of its own.
struct RequestScreen: View {
    let id: String
    @Environment(AppStore.self) private var store
    @State private var switching = false
    private enum Cancellation {
        case single(@MainActor () async throws -> Void)
        case page(RequestPageBatch, RequestPageDiscardSummary)
    }

    @State private var cancellation: Cancellation?
    @State private var cancellationResult: RequestPageCancelResult?
    @State private var confirmDismiss = false
    /// Keeps the history of the earlier exchanges of this request's session, when it has one (docs/specs/ios-session-history.md).
    @State private var historyHolder = RequestHistoryHolder()
    /// The search of the page (see `Find/`): its bar, its shortcuts, and what is on the page that takes part.
    @State private var find = FindSession()

    private var hasNeighbors: Bool {
        store.adjacentRequest(to: id, direction: -1) != nil || store.adjacentRequest(to: id, direction: 1) != nil
    }

    /// The earlier exchanges of this session, once the request qualifies for them: the Mac reads them back and the
    /// request names its session. Made while the page is worked out, so that the first frame has the thread's place.
    private var history: RequestHistory? { historyHolder.history(for: store.displayItem(id: id), store: store) }

    private var errorOwner: String { store.requestPageErrorOwner(for: id) }

    private var menuItem: InboxItem? {
        let visit = store.noteVisit(for: id)
        return visit.map { $0.question ?? $0.anchor ?? $0.lastReadable } ?? store.displayItem(id: id)
    }

    private var retry: RequestPageBatch? {
        cancellationResult?.survivors.flatMap(store.cancellationRetry)
    }

    private var pageToCancel: NoteVisit? {
        guard let visit = store.noteVisit(for: id), !visit.isEmpty,
              (visit.isGroup && visit.question != nil) || retry != nil else { return nil }
        return visit
    }

    /// The menu is there for every request that is known: the search of the page is in it.
    private var hasMore: Bool { menuItem != nil }

    private func canCancel(_ item: InboxItem) -> Bool { item.view?.ask?.isNote == false }

    private struct Opening {
        let id: String
        let canRefreshNote: Bool
        let wakeQuestionID: String?
    }

    private var opening: [Opening] {
        let visit = store.noteVisit(for: id)
        let cards = visit?.members ?? [store.item(id: id)].compactMap { $0 }
        let gatesNoteRead = visit.map { $0.question != nil || $0.reservedQuestionID != nil } ?? false
        return cards.compactMap { item in
            if let visit, gatesNoteRead, item.view?.ask?.isNote == true,
               !store.isNoteEligibleForVisit(item, in: visit) {
                return nil
            }
            return Opening(id: item.id,
                           canRefreshNote: item.view?.ask?.isNote == true && store.requestConnection(macId: item.macId) == .ready,
                           wakeQuestionID: visit?.wakeRefreshQuestionID(for: item))
        }
    }

    var body: some View {
        // The receipt of the request this page takes over from, if it does: the store says so when it
        // moves on. (A page opened any other way has no business with a receipt.)
        let handedOver = store.receipt.flatMap { $0.next == id ? $0 : nil }
        Arrival(from: handedOver, page: RequestPageTransition.shared.snapshot(for: id)) {
            RequestPage(id: id, history: history, cancelFailures: cancellationResult?.failures ?? [])
                .findable(find)
                .background { RequestPageCapture(id: id) }
        }
        // A page of its own for every request: nothing of the last one (its scroll position, what was
        // read of it) is left on this one.
        .id(id)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if hasNeighbors { navigationButtons }
            if hasMore {
                if #available(iOS 26, *), hasNeighbors {
                    ToolbarSpacer(.fixed, placement: .topBarTrailing)
                }
                moreMenu
            }
        }
        .confirmationDialog("Cancel this request?", isPresented: Binding(
            get: { cancellation != nil }, set: { if !$0 { cancellation = nil } }
        ), titleVisibility: .visible, presenting: cancellation) { target in
            switch target {
            case .single(let confirm):
                Button("Cancel request", role: .destructive) {
                    Task { do { try await confirm() } catch { store.reportRequestError(error.userMessage, for: errorOwner) } }
                }
            case .page(let batch, _):
                Button("Cancel request", role: .destructive) { runCancellation(batch) }
                    .disabled(store.pageCancelBlock(batch) != nil)
            }
            Button("Keep it", role: .cancel) {}
        } message: { target in
            switch target {
            case .single: Text("The Agent is told that you cancelled.")
            case .page(_, let summary): Text(verbatim: summary.message)
            }
        }
        .confirmationDialog("Dismiss this confirmation?", isPresented: $confirmDismiss, titleVisibility: .visible) {
            Button("Dismiss", role: .destructive) {
                guard let item = store.displayItem(id: id), let composer = store.confirmComposer(for: item) else { return }
                Task { do { try await store.dismiss(composer, item: item) } catch { store.reportRequestError(error.userMessage, for: item.id) } }
            }
            Button("Keep it", role: .cancel) {}
        } message: {
            Text("The Agent receives the default response, usually a refusal.")
        }
        // The chip on the bar and the menu item only ask for this (`AppStore.removalPrompt`): the page owns the dialog.
        .confirmationDialog(
            "Remove this request for now?",
            isPresented: Binding(
                get: { store.removalPrompt == id },
                set: { if !$0, store.removalPrompt == id { store.removalPrompt = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button("Remove for now") {
                guard let item = menuItem, let row = store.requestPages(store.inboxItems(filter: .all)).rowByMemberID[item.id] else { return }
                PageEditing.commit()
                Task { @MainActor in
                    // Let native editors publish their final composition before the form is saved.
                    await Task.yield()
                    await store.removeForNow(row)
                }
            }
            Button("Keep it", role: .cancel) {}
        } message: {
            Text("Your paired device is offline, so the Agent is not told and keeps waiting. If the request is still waiting when it is back, it shows up here again. Your draft is kept.")
        }
        .alert("Could not send", isPresented: Binding(get: { store.requestErrors[errorOwner] != nil }, set: { if !$0 { store.clearRequestError(for: errorOwner) } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(store.requestErrors[errorOwner] ?? "")
        }
        .overlay(alignment: .top) { if let history { SessionLoadingPill(history: history) } }
        .overlay(alignment: .bottomLeading) { if let history { SessionPullStateProbe(history: history) } }
        // A sibling opened under the same route ID has its own cancellation result.
        .onChange(of: store.noteVisit(for: id)?.epoch) { cancellationResult = nil }
        .onChange(of: id) { old, _ in
            switching = false
            find.dismiss()
            cancellation = nil
            confirmDismiss = false
            if store.removalPrompt == old { store.removalPrompt = nil }
        }
        .background {
            // Open each card independently. A joining question only refreshes siblings with a cached wake route.
            ForEach(opening, id: \.id) { card in
                Color.clear
                    .task(id: card.canRefreshNote) {
                        if let item = store.item(id: card.id) { await store.opened(item) }
                    }
                    .onChange(of: card.wakeQuestionID) { _, questionID in
                        guard let questionID else { return }
                        Task {
                            guard let item = store.item(id: card.id),
                                  store.noteVisit(for: id)?.wakeRefreshQuestionID(for: item) == questionID else { return }
                            await store.opened(item)
                        }
                    }
            }
            .allowsHitTesting(false)
        }
    }

    @ToolbarContentBuilder
    private var navigationButtons: some ToolbarContent {
        ToolbarItemGroup(placement: .topBarTrailing) {
            Button { switchRequest(-1) } label: { Label("Previous request", systemImage: "chevron.backward") }
                .disabled(switching || store.adjacentRequest(to: id, direction: -1) == nil)
                .accessibilityIdentifier("previous-request")
            Button { switchRequest(1) } label: { Label("Next request", systemImage: "chevron.forward") }
                .disabled(switching || store.adjacentRequest(to: id, direction: 1) == nil)
                .accessibilityIdentifier("next-request")
        }
    }

    @ToolbarContentBuilder
    private var moreMenu: some ToolbarContent {
        ToolbarItem(placement: .topBarTrailing) {
            Menu {
                Button("Find", systemImage: "magnifyingglass") { find.present() }
                    .accessibilityIdentifier("request-menu-find")
                if let history {
                    Button("Session history", systemImage: "clock.arrow.circlepath") { Task { await history.reveal() } }
                        .accessibilityIdentifier("request-menu-session-history")
                }
                if let retry {
                    Button("Retry cancellation", systemImage: "arrow.clockwise") {
                        if let current = self.retry { runCancellation(current) }
                    }
                    .disabled(store.pageCancelBlock(retry) != nil)
                    .accessibilityIdentifier("retry-cancellation")
                }
                if let item = menuItem {
                    if store.canRemoveForNow(item) {
                        // Nothing can be sent to an offline Mac, so there is nothing to cancel or dismiss with: all that
                        // is left is to take the request off the list for now.
                        Button("Remove for now", systemImage: "minus.circle") { store.removalPrompt = id }
                            .accessibilityIdentifier("request-menu-remove")
                    } else if pageToCancel != nil || canCancel(item) {
                        Button("Cancel request", systemImage: "xmark.circle", role: .destructive) { presentCancellation() }
                            .disabled(store.finished[id] != nil || !store.isOnline(macId: item.macId))
                    } else if item.view?.confirm?.dismissIndex != nil {
                        Button("Dismiss", systemImage: "xmark.circle", role: .destructive) { confirmDismiss = true }
                            .disabled(store.finished[id] != nil || !store.isOnline(macId: item.macId))
                    }
                }
            } label: { Label("More", systemImage: "ellipsis") }
            .accessibilityIdentifier("request-menu")
        }
    }

    private func presentCancellation() {
        if let visit = pageToCancel {
            let batch = store.captureRequestPage(visit, intent: .cancel)
            cancellation = .page(batch, store.discardSummary(for: batch))
        } else if let item = store.noteVisit(for: id)?.question {
            cancellation = .single(store.captureSingleCancel(item))
        }
    }

    private func runCancellation(_ batch: RequestPageBatch) {
        guard store.pageCancelBlock(batch) == nil else { return }
        cancellationResult = nil
        Task {
            let result = await store.cancelPage(batch)
            if store.isCurrentPage(batch) { cancellationResult = result }
        }
    }

    private func switchRequest(_ direction: Int) {
        guard !switching else { return }
        switching = true
        let current = id
        PageEditing.commit()
        Task { @MainActor in
            // Let native editors publish their final composition before the old page is saved.
            await Task.yield()
            withAnimation(.easeOut(duration: 0.18)) { store.switchRequest(from: current, direction: direction) }
            switching = false
        }
    }
}

/// A request page that takes over from the page that was just sent: the receipt of that page stays
/// where it is, and the new page slides in over it while the receipt gives way a little to the left,
/// as in the system's push.
///
/// This is not a view transition: the old page (it was replaced, and its request is closed) is not
/// kept around to slide away. A transition would keep the old page's whole view tree alive and keep it
/// up to date, and it ran the receipt's own transitions along: the receipt faded out (or was gone at
/// once) and the closed form behind it showed through. The receipt is shown again here, standing by
/// itself, and moved with the page.
private struct Arrival<Content: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The receipt still on screen, until the new page has come to rest.
    @State private var leaving: SentReceipt?
    @State private var leavingPage: RequestPageTransition.Snapshot?
    @State private var arrived: Bool
    private let content: Content

    /// The page keeps the receipt it started with: it is a page of its own for every request (`.id`).
    init(from: SentReceipt?, page: RequestPageTransition.Snapshot? = nil, @ViewBuilder content: () -> Content) {
        _leaving = State(initialValue: from)
        _leavingPage = State(initialValue: page)
        _arrived = State(initialValue: from == nil && page == nil)
        self.content = content()
    }

    var body: some View {
        ZStack {
            ZStack {
                if let leaving { SentReceiptPage(receipt: leaving, settled: true) }
                if let leavingPage { RequestPageSnapshot(snapshot: leavingPage) }
            }
            .visualEffect { view, proxy in view.offset(x: !reduceMotion && arrived ? -proxy.size.width * 0.3 : 0) }
            .opacity(reduceMotion && arrived ? 0 : 1)
            content
                .visualEffect { view, proxy in view.offset(x: !reduceMotion && !arrived ? proxy.size.width : 0) }
                .opacity(reduceMotion && !arrived ? 0 : 1)
        }
        .task {
            guard leaving != nil || leavingPage != nil, !arrived else { return }
            // The page lays itself out for the first time right after it was added, and for a long form
            // that takes a good part of the slide: an animation that started before it would be seen
            // from the middle, or not at all. Whatever else is waiting for the main thread is done by
            // the time this resumes.
            do { try await Task.sleep(for: .milliseconds(60)) } catch { return }
            // A curve with a duration of its own, not a spring, so that the end is known. It starts
            // slowly and comes to rest softly, much like the spring the system's push is made of.
            let curve: Animation = reduceMotion ? .easeOut(duration: 0.2) : .timingCurve(0.3, 0, 0.2, 1, duration: 0.45)
            withAnimation(curve) {
                arrived = true
            } completion: {
                clearDeparture()
            }
            // The receipt must not outlive the slide if the completion does not come.
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            clearDeparture()
        }
        .onDisappear { clearDeparture() }
    }

    private func clearDeparture() {
        if let leavingPage { RequestPageTransition.shared.complete(leavingPage.id) }
        leaving = nil
        leavingPage = nil
    }
}

/// What one request page shows: the form, or what is known of the request while the rest loads, and
/// over it the receipt of the request that was just sent.
private struct RequestPage: View {
    let id: String
    let history: RequestHistory?
    let cancelFailures: [RequestPageCancelResult.Failure]
    @Environment(AppStore.self) private var store
    @State private var presentedVisit = PresentedVisit()

    /// The navigation stack still draws the departing route after the store selects its next visit.
    private final class PresentedVisit {
        private var last: NoteVisit?

        func visit(_ current: NoteVisit?) -> NoteVisit? {
            if let current { last = current }
            return last
        }
    }

    /// The receipt of this page, while it shows one.
    private var receipt: SentReceipt? {
        store.receipt.flatMap { $0.from == id && $0.next != id ? $0 : nil }
    }

    var body: some View {
        Group {
            if let visit = presentedVisit.visit(store.noteVisit(for: id)) {
                SessionRequestPage(visit: visit, history: history, cancelFailures: cancelFailures)
                    .id(visit.epoch)
            } else if let item = store.displayItem(id: id) {
                if item.view?.confirm != nil {
                    ConfirmScreen(item: item, history: history)
                        .todoLinks(macId: item.macId, refs: item.view?.refs ?? [])
                        .agentLinks(macId: item.macId, refs: item.view?.refs ?? [])
                } else {
                    LoadingRequest(item: item)
                }
            } else {
                MissingRequestPage(id: id)
            }
        }
        // The form takes the placeholder's place when the request arrives.
        .animation(.easeOut(duration: 0.2), value: store.displayItem(id: id) != nil)
        // The receipt takes the form's place for the moment between "the Mac took it" and the next page.
        .accessibilityHidden(receipt != nil)
        .overlay {
            if let receipt { SentReceiptPage(receipt: receipt) }
        }
    }
}

/// What a page shows once the Mac took the reply: a plain page of its own, so that what follows
/// (the next request sliding in) reads as a new page and not as the same form changing.
private struct SentReceiptPage: View {
    let receipt: SentReceipt
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The page itself fades in over the form it replaces, and the symbol and the text come after it.
    @State private var visible: Bool
    @State private var shown: Bool

    /// `settled` shows the page as it is when it has been up for a while (the copy that slides away).
    init(receipt: SentReceipt, settled: Bool = false) {
        self.receipt = receipt
        _visible = State(initialValue: settled)
        _shown = State(initialValue: settled)
    }

    var body: some View {
        ZStack {
            Color(.systemGroupedBackground).ignoresSafeArea()
            VStack(spacing: 16) {
                Image(systemName: receipt.outcome.symbol)
                    .font(.system(size: 72))
                    .foregroundStyle(receipt.outcome == .answered && receipt.receivedOnly ? NoteAppearance.ink : receipt.outcome.color)
                    .symbolEffect(.bounce, options: .nonRepeating, value: shown)
                    .scaleEffect(shown || reduceMotion ? 1 : 0.5)
                    .opacity(shown || reduceMotion ? 1 : 0)
                VStack(spacing: 6) {
                    title.font(.title2.weight(.semibold))
                    if let summary = receipt.summary {
                        HStack(spacing: 8) {
                            AgentBadge(agent: summary.agent, size: 22)
                            Text(verbatim: summary.agent.label + (summary.project.name.isEmpty ? "" : " · " + summary.project.name))
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                }
                .opacity(shown || reduceMotion ? 1 : 0)
                .offset(y: shown || reduceMotion ? 0 : 8)
            }
            .padding(.horizontal, 32)
        }
        .opacity(visible ? 1 : 0)
        .onAppear {
            guard !visible else { return }
            withAnimation(.easeOut(duration: 0.2)) { visible = true }
            withAnimation(reduceMotion ? nil : .spring(duration: 0.5, bounce: 0.35)) { shown = true }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("sent-receipt")
    }

    private var title: Text {
        switch receipt.outcome {
        case .answered: receipt.receivedOnly ? Text("note.received") : Text("Sent")
        case .cancelled: Text("Cancelled")
        case .dismissed: Text("Dismissed")
        default: Text(receipt.outcome.title(by: nil))
        }
    }
}

/// The page of a request the phone does not have: on its way (a tapped notification is ahead of the
/// request itself), out of reach, or gone. Only the last says "unavailable".
private struct MissingRequestPage: View {
    let id: String
    @Environment(AppStore.self) private var store

    var body: some View {
        let missing = store.missingRequest(id: id)
        if missing == .gone {
            ContentUnavailableView("Request unavailable", systemImage: "tray", description: Text("It was answered or cancelled."))
        } else {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if let hint = store.hint(for: id) { HintCard(hint: hint) }
                    status(missing)
                }
                .readableWidth()
                .pageMargins()
                .padding(.vertical)
            }
            .background(Color(.systemGroupedBackground))
            .accessibilityIdentifier("request-placeholder")
        }
    }

    @ViewBuilder
    private func status(_ missing: MissingRequest) -> some View {
        if missing == .unreachable {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text("The origin device is not reachable").font(.subheadline.weight(.semibold))
                    Text("The request shows up here when it is back, if it is still waiting.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                }
            } icon: {
                Image(systemName: "wifi.exclamationmark").foregroundStyle(.orange)
            }
            .card()
        } else {
            HStack(spacing: 8) {
                ProgressView()
                Text("Loading the full request…").foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// What the notification said: who asks, from which Mac, and the start of the question.
private struct HintCard: View {
    let hint: NotificationHint

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: hint.title).font(.headline)
            if !hint.subtitle.isEmpty {
                Text(verbatim: hint.subtitle).font(.footnote).foregroundStyle(.secondary)
            }
            if !hint.body.isEmpty {
                Text(verbatim: hint.body).font(.body).padding(.top, 6)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .card()
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("request-placeholder-hint")
    }
}

/// A request the phone knows by its summary, whose full text has not come yet. It is only on its way while the link to
/// its Mac is up: the line under the summary says what is wrong with the link otherwise, as the forms' bars do
/// (`RequestConnectionNotice`), and is the spinner and "Loading…" when nothing is.
private struct LoadingRequest: View {
    let item: InboxItem
    @Environment(AppStore.self) private var store

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                RequestHeader(item: item)
                Text(verbatim: item.summary.preview).font(.body)
                status
            }
            .readableWidth()
            .pageMargins()
            .padding(.vertical)
        }
        .background(Color(.systemGroupedBackground))
    }

    @ViewBuilder
    private var status: some View {
        let notice = store.requestConnection(macId: item.macId).notice(
            offlineText: "The device is offline. The request loads when it is back.",
            updatingText: "The origin device is updating. The request loads when it is back.",
            removable: store.canRemoveForNow(item)
        )
        let row = HStack(spacing: 8) {
            if let notice {
                if notice.progressing {
                    ProgressView()
                } else {
                    Image(systemName: "wifi.exclamationmark").foregroundStyle(notice.color).accessibilityHidden(true)
                }
                Text(notice.text).foregroundStyle(notice.color).accessibilityIdentifier("request-connection")
                if let action = notice.action { NoticeActionWords(action: action) }
            } else {
                ProgressView()
                Text("Loading the full request…").foregroundStyle(.secondary).accessibilityIdentifier("request-loading")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        if notice?.action != nil {
            // The row says what to do about it, and is all of it a button (the way out of an offline Mac).
            Button { store.removalPrompt = item.id } label: { row.contentShape(.rect) }
                .buttonStyle(.plain)
                .accessibilityIdentifier("hint-remove")
        } else {
            row
        }
    }
}

/// Who asks, about which project, on which Mac, and when.
struct RequestHeader: View {
    let item: InboxItem
    var showsDate = true
    @Environment(AppStore.self) private var store
    @State private var showSessionInfo = false

    private var sessionInfo: RequestSessionInfo? { item.view?.sessionInfo }
    /// The mark the Mac put on the session that asks (docs/specs/session-marks.md).
    private var mark: MarkView? { store.mark(of: item) }
    private var compactModel: String? {
        TaskTexts.compactModel(model: sessionInfo?.model, reasoning: sessionInfo?.reasoning)
    }
    private var isMaxMode: Bool { sessionInfo?.maxMode == true }

    private var showsMetaLine: Bool {
        showsDate || compactModel != nil || isMaxMode
    }

    var body: some View {
        HStack(spacing: 12) {
            AgentBadge(agent: item.summary.agent, size: 44, mark: mark, cutout: Color(.systemGroupedBackground))
            VStack(alignment: .leading, spacing: 2) {
                if let title = item.sessionTitle {
                    // The session's title leads; who asks and where from moves into a small line beneath it.
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(verbatim: title)
                            .font(.headline)
                            .lineLimit(2)
                            .accessibilityIdentifier("request-title")
                        if let mark { MarkLabelPill(mark: mark) }
                    }
                    HStack(alignment: .center, spacing: 4) {
                        Text(verbatim: [item.summary.agent.label, item.summary.project.name, item.macName].filter { !$0.isEmpty }.joined(separator: " · "))
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .accessibilityIdentifier("request-origin")
                        if !showsMetaLine {
                            SessionInfoDisclosureButton(font: .footnote, accessibilityIdentifier: "request-session-info-button") {
                                showSessionInfo = true
                            }
                        }
                    }
                } else {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(item.summary.agent.label).font(.headline)
                        if let mark { MarkLabelPill(mark: mark) }
                    }
                    HStack(alignment: .center, spacing: 4) {
                        HStack(spacing: 5) {
                            if !item.summary.project.name.isEmpty {
                                Image(systemName: "folder.fill").imageScale(.small)
                                Text(item.summary.project.name)
                                Text("·")
                            }
                            Image(systemName: store.macIcon(for: item.macId).sfSymbol).imageScale(.small)
                            Text(item.macName)
                        }
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        if !showsMetaLine {
                            SessionInfoDisclosureButton(font: .footnote, accessibilityIdentifier: "request-session-info-button") {
                                showSessionInfo = true
                            }
                        }
                    }
                }
                if showsMetaLine {
                    HStack(alignment: .center, spacing: 4) {
                        metaLine
                            .font(.caption)
                            .foregroundStyle(.tertiary)
                            .lineLimit(1)
                            .accessibilityIdentifier("request-meta")
                        if isMaxMode {
                            MaxModeBadge()
                        }
                        SessionInfoDisclosureButton(font: .caption, accessibilityIdentifier: "request-session-info-button") {
                            showSessionInfo = true
                        }
                    }
                }
            }
            Spacer(minLength: 0)
        }
        .contentShape(.rect)
        .onTapGesture { showSessionInfo = true }
        .sessionMarkMenu(SessionMarkTarget(request: item), hidden: item.view == nil)
        .sessionInfoSheet(isPresented: $showSessionInfo, detail: SessionInfoDetail(item: item))
    }

    @ViewBuilder
    private var metaLine: some View {
        let dateText = showsDate ? item.createdAt.formatted(.dateTime.month().day().hour().minute()) : nil
        let joined = [dateText, compactModel].compactMap { $0 }.joined(separator: " · ")
        if !joined.isEmpty {
            Text(verbatim: joined)
        }
    }
}

/// Shown when the last submission did not get through.
struct FailedSubmissionNotice: View {
    let item: InboxItem
    @Environment(AppStore.self) private var store

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("Your reply was not delivered", systemImage: "exclamationmark.triangle.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.red)
            if todoGone {
                // Nothing to send again: the answer named a todo that is no longer in the queue (the page has
                // read the queue again and let go of it).
                Text("A todo you picked is no longer on the list. The list is up to date now: choose again and send.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                Button("Choose again") { Task { await store.discardFailure(item) } }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("choose-again")
            } else {
                Text("The device did not confirm it. You can send it again or discard it and edit your answer.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                HStack {
                    Button("Send again") {
                        PageEditing.commit()
                        guard let live = store.item(id: item.id) else { return }
                        let retry = store.captureRetry(live)
                        Task {
                            do { _ = try await retry() } catch { store.reportRequestError(error.userMessage, for: item.id) }
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(!store.canRetry(item))
                    Button("Discard", role: .destructive) { Task { await store.discardFailure(item) } }
                        .buttonStyle(.bordered)
                }
            }
        }
        .card()
    }

    private var todoGone: Bool {
        if case .failed(_, Wire.todoGone) = item.state { true } else { false }
    }
}
