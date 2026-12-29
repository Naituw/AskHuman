import SwiftUI
import AHCore
import AHProtocol

/// The Agents tab: every session on the paired Macs, the ones waiting for you first.
struct AgentsScreen: View {
    @Environment(AppStore.self) private var store
    @Binding var showPairing: Bool

    var body: some View {
        ColumnsOrStack {
            AgentsColumns(showPairing: $showPairing)
        } stack: {
            stack
        }
        .sheet(isPresented: Binding(get: { store.isTaskSheetPresented }, set: { if !$0 { store.dismissNewTask() } })) {
            NewTaskSheet()
        }
    }

    /// The phone's way: the list, and the session pushed over it.
    @ViewBuilder
    private var stack: some View {
        @Bindable var store = store
        NavigationStack(path: $store.agentPath) {
            Group {
                if store.hasPairedMacs {
                    AgentsList().awayStrip()
                } else {
                    OnboardingView(showPairing: $showPairing)
                }
            }
            .modifier(AgentsBar())
            .navigationDestination(for: String.self) { id in
                AgentDetailScreen(id: id).prefersToolbarItemsOverTabBar()
            }
            .prefersToolbarItemsOverTabBar()
        }
    }
}

/// A wide window: the sessions on the left, and on the right the one that was picked from them.
///
/// What the list has picked is what the tab has open (`agentPath` holds that one session, as it does on
/// the phone), so a session opened from a notification or a banner is the one the list shows as picked.
private struct AgentsColumns: View {
    @Environment(AppStore.self) private var store
    @Binding var showPairing: Bool

    var body: some View {
        let open = store.agentPath.last
        // Before the Macs have answered nobody knows whether one is paired: the list stays until they say
        // so, as it does for everyone who has one.
        let hasList = store.hasPairedMacs || !store.hasState
        ListDetailColumns(hasList: hasList, opened: open) {
            AgentsList(selection: selection)
                .awayStrip()
                .modifier(AgentsBar())
        } detail: {
            if !hasList {
                OnboardingView(showPairing: $showPairing)
            } else if let open {
                AgentDetailScreen(id: open)
                    // Each session has its own page: what is typed or shown on one is not carried to the next.
                    .id(open)
            } else {
                DetailPlaceholder(
                    title: "Select a session", symbol: "person.2.wave.2",
                    message: "Pick one from the list to follow it and talk to it."
                )
            }
        }
    }

    private var selection: Binding<String?> {
        Binding(
            get: { store.agentPath.last },
            set: { id in
                if let id {
                    if store.agentPath.last != id { store.agentPath = [id] }
                } else if !store.agentPath.isEmpty {
                    store.agentPath = []
                }
            }
        )
    }
}

/// The title and the buttons in the bar of the list of sessions.
private struct AgentsBar: ViewModifier {
    @Environment(AppStore.self) private var store
    @State private var showAway = false

    func body(content: Content) -> some View {
        content
            .navigationTitle("Agents")
            .navigationBarTitleDisplayMode(.inline)
            .sheet(isPresented: $showAway) { AwayStartSheet() }
            .toolbar {
                if store.hasPairedMacs {
                    ToolbarItem(placement: .principal) { SyncTitle(title: "Agents") }
                }
                // The only thing to filter by is the Mac.
                if store.macs.count > 1 {
                    ToolbarItem(placement: .topBarLeading) { AgentFilterMenu() }
                }
                // Away mode: hollow while it is off, solid teal while it is on (docs/specs/special-replies.md D32).
                if store.hasPairedMacs, store.offersAway {
                    ToolbarItem(placement: .topBarTrailing) { AwayToolbarButton(showSheet: $showAway) }
                }
                if !store.taskMacs.isEmpty {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button {
                            store.presentNewTask()
                        } label: {
                            Image(systemName: "square.and.pencil")
                        }
                        .accessibilityLabel("New task")
                        .accessibilityIdentifier("new-task")
                    }
                }
            }
    }
}

private struct AgentsList: View {
    @Environment(AppStore.self) private var store
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// Set where the list is the left column of two: a row is picked, not pushed.
    var selection: Binding<String?>?
    @State private var brokerTrouble = false
    @State private var loadingTooLong = false

    var body: some View {
        let sections = store.agentSections()
        let tasks = store.openTasks
        let readiness = store.listReadiness
        let isSidebar = selection != nil
        List {
            if store.agentFilter != .all {
                FilterNote(name: filterName) { store.agentFilter = .all }
                    .listRowBackground(isSidebar ? Color.clear : nil)
                    .listRowSeparator(isSidebar ? .hidden : .automatic)
            }
            ConnectionNotices(scope: .agents, brokerTrouble: brokerTrouble)
            if sections.isEmpty, tasks.isEmpty, readiness == .loading, !loadingTooLong {
                SkeletonRows()
                    .listRowBackground(isSidebar ? Color.clear : nil)
                    .listRowSeparator(isSidebar ? .hidden : .automatic)
            }
            if !tasks.isEmpty {
                Section {
                    ForEach(Array(tasks.enumerated()), id: \.element.id) { index, task in
                        let showsSeparator = isSidebar && index + 1 < tasks.count
                        Button { store.presentTaskProgress(task.id) } label: { TaskRow(task: task) }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("task-row-\(task.id)")
                            .pickedRow(
                                isSidebar ? false : nil,
                                card: .sidebar,
                                showsSeparator: showsSeparator,
                                separatorLeadingOffset: SidebarRowMetrics.taskSeparatorLeadingOffset
                            )
                    }
                } header: {
                    Text("Starting").font(.footnote.weight(.semibold)).textCase(nil)
                }
                .listSectionSeparator(isSidebar ? .hidden : .automatic)
            }
            ForEach(sections) { section in
                let entries = section.entries
                Section {
                    ForEach(Array(entries.enumerated()), id: \.element.id) { index, entry in
                        let isPicked = picked(entry)
                        let nextIsPicked = index + 1 < entries.count && picked(entries[index + 1])
                        let showsSeparator = isSidebar && index + 1 < entries.count && !isPicked && !nextIsPicked
                        switch entry {
                        case .session(let treeRow):
                            row(treeRow, picked: isPicked, showsSeparator: showsSeparator)
                        case .disclosure(let foldRow):
                            disclosure(foldRow, showsSeparator: showsSeparator)
                        }
                    }
                } header: {
                    AgentSectionTitle(id: section.id, count: section.count)
                }
                .listSectionSeparator(isSidebar ? .hidden : .automatic)
            }
        }
        .sidebarColumnListStyle(selection != nil)
        .emptyState {
            // An empty list only means "no sessions" once the Macs have answered.
            if sections.isEmpty, tasks.isEmpty {
                switch readiness {
                case .ready: EmptyAgents(filtered: store.agentFilter != .all)
                case .unreachable: UnreachableAgents()
                case .loading: if loadingTooLong { SlowAgents() }
                }
            }
        }
        .refreshable { await store.refresh() }
        .raised($brokerTrouble, after: 10, while: store.syncStatus == .reconnecting)
        .raised($loadingTooLong, after: 15, while: readiness == .loading)
    }

    private static let treeSidebarInsets = EdgeInsets(
        top: 0,
        leading: SidebarRowMetrics.sidebar.leading,
        bottom: 0,
        trailing: SidebarRowMetrics.sidebar.trailing
    )

    private func picked(_ entry: AgentSectionEntry) -> Bool {
        guard case .session(let row) = entry else { return false }
        return selection?.wrappedValue == row.id
    }

    @ViewBuilder
    private func disclosure(_ row: AgentFoldRow, showsSeparator: Bool) -> some View {
        let isSidebar = selection != nil
        let content = AgentFoldDisclosureRow(row: row, compact: isSidebar) {
            withAnimation(reduceMotion ? nil : .snappy(duration: 0.22)) {
                store.toggleAgentFold(row.parentId)
            }
        }
        if isSidebar {
            content.pickedRow(
                false, card: .sidebar,
                insets: Self.treeSidebarInsets,
                showsSeparator: showsSeparator, separatorLeadingOffset: content.indent + 18
            )
        } else {
            content
                .zeroVerticalListRowInsets()
                .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] + content.indent + 18 }
        }
    }

    @ViewBuilder
    private func row(_ row: AgentTreeRow, picked: Bool, showsSeparator: Bool) -> some View {
        let item = row.item
        let content = AgentRow(row: row, showMac: store.macs.count > 1, compact: selection != nil)
        if let selection {
            content.pickable(
                picked: picked,
                card: .sidebar,
                insets: Self.treeSidebarInsets,
                showsSeparator: showsSeparator,
                separatorLeadingOffset: SidebarRowMetrics.agentSeparatorLeadingOffset + content.indent
            ) {
                selection.wrappedValue = item.id
            }
            .accessibilityIdentifier("agent-row-\(item.agentKey)")
            .sessionMarkMenu(SessionMarkTarget(agent: item))
        } else {
            NavigationLink(value: item.id) { content }
                .zeroVerticalListRowInsets()
                .alignmentGuide(.listRowSeparatorLeading) { $0[.leading] + content.indent + 46 }
                .accessibilityIdentifier("agent-row-\(item.agentKey)")
                .sessionMarkMenu(SessionMarkTarget(agent: item))
        }
    }

    private var filterName: String {
        switch store.agentFilter {
        case .all: ""
        case .mac(let id): store.macs.first { $0.id == id }?.name ?? ""
        }
    }
}

private extension View {
    /// Removes only the vertical `List` row insets so tree guide rails span the full cell height
    /// while keeping the system's horizontal insets in compact `.insetGrouped` lists.
    @ViewBuilder
    func zeroVerticalListRowInsets() -> some View {
        if #available(iOS 26, *) {
            listRowInsets(.vertical, 0)
        } else {
            listRowInsets(EdgeInsets(top: 0, leading: 20, bottom: 0, trailing: 20))
        }
    }
}

/// A task that was sent and has no Agent session yet.
private struct TaskRow: View {
    let task: TaskProgress

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            ZStack {
                if task.isActive {
                    ProgressView()
                } else {
                    Image(systemName: task.stage == "unmatched" ? "questionmark.circle.fill" : "xmark.octagon.fill")
                        .foregroundStyle(task.stage == "unmatched" ? Color.orange : Color.red)
                }
            }
            .frame(width: 36, height: 36)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: task.agentLabel + " · " + task.workspace)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)
                Text(verbatim: task.text)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                status.font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
            Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.tertiary)
        }
        .padding(.vertical, 4)
        .contentShape(Rectangle())
    }

    private var status: Text {
        switch task.stage {
        case "failed", "lost": Text("Not started")
        case "unmatched": Text("Has not reported in")
        case "launched": Text("Waiting for the session…")
        default: Text("Starting…")
        }
    }
}

private struct AgentSectionTitle: View {
    let id: String
    let count: Int

    var body: some View {
        HStack(spacing: 6) {
            StatusDot(color: color)
            title.lineLimit(1)
            Text("\(count)").foregroundStyle(.secondary).lineLimit(1)
        }
        .font(.footnote.weight(.semibold))
        .textCase(nil)
    }

    private var title: Text {
        switch id {
        case "waiting": Text("Waiting for you")
        case "working": Text("Working")
        case "ended": Text("Session ended")
        default: Text("Idle")
        }
    }

    private var color: Color {
        switch id {
        case "waiting": .orange
        case "working": .green
        default: .gray
        }
    }
}

private struct EmptyAgents: View {
    @Environment(AppStore.self) private var store
    let filtered: Bool

    var body: some View {
        if filtered {
            ContentUnavailableView("No matching sessions", systemImage: "line.3.horizontal.decrease.circle", description: Text("Change the filter to see the others."))
        } else {
            ContentUnavailableView {
                Label("No Agent sessions", systemImage: "person.2.wave.2")
            } description: {
                Text("Start an Agent on a paired device, or create a task from here.")
            } actions: {
                if !store.taskMacs.isEmpty {
                    Button("New task") { store.presentNewTask() }
                        .buttonStyle(.borderedProminent)
                }
            }
        }
    }
}

/// No Mac can be reached, so no sessions can be listed.
private struct UnreachableAgents: View {
    var body: some View {
        ContentUnavailableView(
            "Your devices are not reachable", systemImage: "desktopcomputer.trianglebadge.exclamationmark",
            description: Text("Agent sessions show up here while a device is connected.")
        )
    }
}

/// A Mac that stays silent for long: say so instead of showing grey bars for ever.
private struct SlowAgents: View {
    var body: some View {
        ContentUnavailableView(
            "Waiting for the device", systemImage: "hourglass",
            description: Text("It has not answered yet. Pull down to try again.")
        )
    }
}

// MARK: filter

private struct AgentFilterMenu: View {
    @Environment(AppStore.self) private var store

    var body: some View {
        @Bindable var store = store
        Menu {
            Picker("Show", selection: $store.agentFilter) {
                Label("All devices", systemImage: "person.2.wave.2").tag(AgentFilter.all)
            }
            .pickerStyle(.inline)
            Picker("Device", selection: $store.agentFilter) {
                ForEach(store.macs) { mac in
                    Label(mac.name, systemImage: mac.effectiveIcon.sfSymbol).tag(AgentFilter.mac(mac.id))
                }
            }
            .pickerStyle(.inline)
        } label: {
            FilterIcon(active: store.agentFilter != .all)
        }
        .accessibilityLabel("Filter")
        .accessibilityIdentifier("filter-menu")
    }
}
