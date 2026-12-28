import SwiftUI
import AHCore
import AHProtocol

struct InboxScreen: View {
    @Environment(AppStore.self) private var store
    @Binding var showPairing: Bool

    var body: some View {
        // A wide window shows the list beside the request that was picked, and shows them from the first
        // frame on: the page of a tab that changes from a stack to columns (the Macs have answered, or the
        // first one was paired) is where an iPad's bar at the top goes wrong.
        ColumnsOrStack {
            InboxColumns(showPairing: $showPairing)
        } stack: {
            stack
        }
    }

    /// The phone's way: the list, and the request pushed over it.
    @ViewBuilder
    private var stack: some View {
        @Bindable var store = store
        NavigationStack(path: $store.inboxPath) {
            Group {
                if store.hasPairedMacs {
                    InboxList().awayStrip()
                } else {
                    OnboardingView(showPairing: $showPairing)
                }
            }
            .navigationTitle("Inbox")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                // The filter lives in the bar, not in a strip under it: on iOS 26 the bar's edge
                // effect blurs whatever is pinned there, which made the header tall and murky.
                if store.hasPairedMacs {
                    ToolbarItem(placement: .principal) { SyncTitle(title: "Inbox") }
                    ToolbarItem(placement: .topBarLeading) { InboxFilterMenu() }
                }
            }
            .navigationDestination(for: String.self) { id in
                RequestScreen(id: id).prefersToolbarItemsOverTabBar()
            }
            .prefersToolbarItemsOverTabBar()
        }
    }
}

/// A wide window: the list on the left, and on the right the request that was picked from it.
///
/// What the list has selected is what the inbox has open (`inboxPath` holds that one request, as it
/// does on the phone), so a request opened from a notification, a banner or the arrows is the one the
/// list shows as picked, and going back to the list is an empty selection.
private struct InboxColumns: View {
    @Environment(AppStore.self) private var store
    @Binding var showPairing: Bool
    @Environment(InboxAttachmentDrop.self) private var drop
    @State private var manualRevealRequest = 0

    var body: some View {
        let open = store.inboxPath.last
        // Before the Macs have answered nobody knows whether one is paired: the list stays until they
        // say so, as it does for everyone who has one.
        let hasList = store.hasPairedMacs || !store.hasState
        ListDetailColumns(
            hasList: hasList,
            opened: open,
            revealRequest: store.inboxSidebarRevealTick + manualRevealRequest,
            dragReveal: drop.revealSidebar
        ) {
            InboxList(selection: selection)
                .awayStrip()
                .navigationTitle("Inbox")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .principal) { SyncTitle(title: "Inbox") }
                    ToolbarItem(placement: .topBarLeading) { InboxFilterMenu() }
                }
        } detail: {
            if !hasList {
                OnboardingView(showPairing: $showPairing)
            } else if let open {
                RequestScreen(id: open)
            } else {
                InboxDetailPlaceholder { manualRevealRequest += 1 }
            }
        }
    }

    private var selection: Binding<String?> {
        Binding(
            get: { store.inboxPath.last },
            set: { id in
                if let id {
                    store.openFromList(id)
                } else if !store.inboxPath.isEmpty {
                    store.inboxPath = []
                }
            }
        )
    }
}

/// State-aware Inbox detail placeholder shown when no request is open in a two-column window.
/// Never auto-opens or marks requests as read; instead reflects the live queue state and offers
/// direct actions to open the newest request or reveal the list.
private struct InboxDetailPlaceholder: View {
    @Environment(AppStore.self) private var store
    @Environment(\.isSidebarOverlay) private var isSidebarOverlay
    let onRevealList: () -> Void

    var body: some View {
        let rows = store.inboxSections().flatMap { store.requestPages($0.items).rows }
        let matchingCount = rows.count
        let totalPending = store.filter == .all ? matchingCount : store.inboxRowCount
        let readiness = store.listReadiness

        EmptyStateCenter {
            ZStack {
                if let latestRowID = rows.first?.id {
                    ContentUnavailableView {
                        Label("\(matchingCount) pending requests", systemImage: "tray.full")
                    } description: {
                        if isSidebarOverlay {
                            Text("Show the list or open directly.")
                        } else {
                            Text("Pick one from the list to read and answer it.")
                        }
                    } actions: {
                        Button {
                            store.openFromList(latestRowID)
                        } label: {
                            if matchingCount == 1 {
                                Text("Open request")
                            } else {
                                Text("Open latest")
                            }
                        }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("inbox-placeholder-open-latest")

                        if isSidebarOverlay {
                            Button("Show list", action: onRevealList)
                                .buttonStyle(.bordered)
                                .accessibilityIdentifier("inbox-placeholder-show-list")
                        }
                    }
                } else if totalPending > 0 {
                    ContentUnavailableView {
                        Label("No matching requests", systemImage: "line.3.horizontal.decrease.circle")
                    } description: {
                        Text("\(totalPending) pending requests hidden by the current filter.")
                    } actions: {
                        Button("Show all") {
                            store.filter = .all
                            if isSidebarOverlay { onRevealList() }
                        }
                        .buttonStyle(.borderedProminent)
                        .accessibilityIdentifier("inbox-placeholder-clear-filter")
                    }
                } else {
                    switch readiness {
                    case .ready:
                        ContentUnavailableView(
                            "All caught up",
                            systemImage: "checkmark.circle",
                            description: Text("Nothing is waiting for your answer.")
                        )
                    case .unreachable:
                        ContentUnavailableView(
                            "Your computers are not reachable",
                            systemImage: "desktopcomputer.trianglebadge.exclamationmark",
                            description: Text("Requests show up here as soon as a computer is connected.")
                        )
                    case .loading:
                        ContentUnavailableView("Syncing…", systemImage: "tray")
                    }
                }
            }
        }
        .background(Color(.systemGroupedBackground))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("detail-placeholder")
    }
}

private struct InboxList: View {
    @Environment(AppStore.self) private var store
    /// Set where the list is the left column of two: a row is picked, not pushed.
    var selection: Binding<String?>?
    @State private var brokerTrouble = false
    @State private var loadingTooLong = false

    var body: some View {
        let sections = store.inboxSections()
        let readiness = store.listReadiness
        let isSidebar = selection != nil
        List {
            if store.filter != .all {
                FilterNote(name: filterName) { store.filter = .all }
                    .listRowBackground(isSidebar ? Color.clear : nil)
                    .listRowSeparator(isSidebar ? .hidden : .automatic)
            }
            ConnectionNotices(scope: .inbox, brokerTrouble: brokerTrouble)
            if sections.isEmpty, readiness == .loading, !loadingTooLong {
                SkeletonRows()
                    .listRowBackground(isSidebar ? Color.clear : nil)
                    .listRowSeparator(isSidebar ? .hidden : .automatic)
            }
            ForEach(sections) { section in
                let projection = store.requestPages(section.items)
                let rows = projection.rows
                let selected = store.noteVisit.map { $0.anchor?.id } ?? selection?.wrappedValue
                let picked = selected.flatMap { projection.rowByMemberID[$0]?.id }
                Section {
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, group in
                        let isPicked = picked == group.id
                        let nextIsPicked = index + 1 < rows.count && picked == rows[index + 1].id
                        let showsSeparator = isSidebar && index + 1 < rows.count && !isPicked && !nextIsPicked
                        row(group, picked: isPicked, showsSeparator: showsSeparator)
                            .background(InboxDropTarget(.row(group)))
                            .overlay { InboxDropFeedback(id: group.id) }
                            .accessibilityIdentifier("inbox-row-\(group.anchor.requestId)")
                            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                if store.canRemoveForNow(group.anchor) {
                                    Button { Task { await store.removeForNow(group) } } label: {
                                        Label("Remove for now", systemImage: "minus.circle")
                                    }
                                    .accessibilityIdentifier("swipe-remove-\(group.anchor.requestId)")
                                } else if store.canReceiveAll(group) {
                                    Button { Task { await store.receiveAll(group) } } label: {
                                        Label("All received", systemImage: "checkmark")
                                    }
                                    .tint(NoteAppearance.ink)
                                    .accessibilityIdentifier("swipe-receive-\(group.anchor.requestId)")
                                }
                            }
                    }
                } header: {
                    SectionTitle(section: section, showMac: store.macs.count > 1)
                }
                .listSectionSeparator(isSidebar ? .hidden : .automatic)
            }
        }
        .sidebarColumnListStyle(isSidebar)
        .emptyState {
            // An empty list only means "nothing waiting" once the Macs have answered.
            if sections.isEmpty {
                switch readiness {
                case .ready: EmptyInbox(filtered: store.filter != .all)
                case .unreachable: UnreachableInbox()
                case .loading: if loadingTooLong { SlowInbox() }
                }
            }
        }
        .refreshable { await store.refresh() }
        .raised($brokerTrouble, after: 10, while: store.syncStatus == .reconnecting)
        .raised($loadingTooLong, after: 15, while: readiness == .loading)
    }

    @ViewBuilder
    private func row(_ row: RequestPageRow, picked: Bool, showsSeparator: Bool) -> some View {
        let isSidebar = selection != nil
        let content = InboxRow(
            item: row.displayed, hasDraft: row.hasDraft, landsArrival: isSidebar,
            compact: isSidebar, group: row.isGroup ? row : nil
        )
        if let selection {
            content.pickable(
                picked: picked,
                card: .sidebar,
                showsSeparator: showsSeparator,
                separatorLeadingOffset: SidebarRowMetrics.inboxSeparatorLeadingOffset
            ) {
                selection.wrappedValue = row.id
            }
            .sessionMarkMenu(SessionMarkTarget(request: row.displayed), hidden: row.displayed.view == nil)
        } else {
            NavigationLink(value: row.id) { content }
                .sessionMarkMenu(SessionMarkTarget(request: row.displayed), hidden: row.displayed.view == nil)
        }
    }

    private var filterName: String {
        switch store.filter {
        case .all: ""
        case .mac(let id): store.macs.first { $0.id == id }?.name ?? ""
        case .asks: String(localized: "Questions")
        case .confirms: String(localized: "Confirmations")
        }
    }
}

private struct SectionTitle: View {
    let section: InboxSection
    let showMac: Bool

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "folder.fill")
                .foregroundStyle(.secondary)
                .imageScale(.small)
            Text(section.projectName.isEmpty ? String(localized: "No project") : section.projectName)
                .lineLimit(1)
                .layoutPriority(1)
            if showMac {
                Text("·").foregroundStyle(.tertiary)
                Text(section.macName)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
        }
        .font(.footnote.weight(.semibold))
        .textCase(nil)
    }
}

private struct EmptyInbox: View {
    let filtered: Bool

    var body: some View {
        if filtered {
            ContentUnavailableView("No matching requests", systemImage: "line.3.horizontal.decrease.circle", description: Text("Change the filter to see the others."))
        } else {
            ContentUnavailableView("All caught up", systemImage: "checkmark.circle", description: Text("Nothing is waiting for your answer."))
        }
    }
}

/// No Mac can be reached, so there is nothing to list: that is not the same as nothing waiting.
private struct UnreachableInbox: View {
    var body: some View {
        ContentUnavailableView(
            "Your computers are not reachable", systemImage: "desktopcomputer.trianglebadge.exclamationmark",
            description: Text("Requests show up here as soon as a computer is connected.")
        )
    }
}

/// A Mac that stays silent for long: say so instead of showing grey bars for ever.
private struct SlowInbox: View {
    var body: some View {
        ContentUnavailableView(
            "Waiting for your computer", systemImage: "hourglass",
            description: Text("It has not answered yet. Pull down to try again.")
        )
    }
}

// MARK: filter

private struct InboxFilterMenu: View {
    @Environment(AppStore.self) private var store

    var body: some View {
        @Bindable var store = store
        Menu {
            Picker("Show", selection: $store.filter) {
                Label("All", systemImage: "tray.full").tag(InboxFilter.all)
                Label("Questions", systemImage: "questionmark.bubble").tag(InboxFilter.asks)
                Label("Confirmations", systemImage: "checkmark.shield").tag(InboxFilter.confirms)
            }
            .pickerStyle(.inline)
            if store.macs.count > 1 {
                Picker("Computer", selection: $store.filter) {
                    ForEach(store.macs) { mac in
                        Label(mac.name, systemImage: mac.effectiveIcon.sfSymbol).tag(InboxFilter.mac(mac.id))
                    }
                }
                .pickerStyle(.inline)
            }
        } label: {
            FilterIcon(active: store.filter != .all)
        }
        .accessibilityLabel("Filter")
        .accessibilityIdentifier("filter-menu")
    }
}
