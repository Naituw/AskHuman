import SwiftUI
import AHCore
import AHProtocol
import AHStore

struct HistoryScreen: View {
    @Environment(AppStore.self) private var store
    /// The entry that is open: the one pushed over the list on a phone, the one beside it in a wide window.
    /// Both ends read it from here, so a window that changes from one to the other keeps what was open.
    @State private var opened: String?

    var body: some View {
        ColumnsOrStack {
            HistoryColumns(opened: $opened)
        } stack: {
            NavigationStack(path: Binding(get: { opened.map { [$0] } ?? [] }, set: { opened = $0.last })) {
                HistoryList()
                    .awayStrip()
                    .navigationDestination(for: String.self) { id in
                        Group {
                            if let entry = store.history.first(where: { $0.id == id }) {
                                HistoryDetailScreen(entry: entry)
                            } else {
                                ContentUnavailableView("Entry removed", systemImage: "trash")
                            }
                        }
                        .prefersToolbarItemsOverTabBar()
                    }
                    .prefersToolbarItemsOverTabBar()
            }
        }
    }
}

/// A wide window: the history on the left, and on the right the entry that was picked from it.
private struct HistoryColumns: View {
    @Environment(AppStore.self) private var store
    @Binding var opened: String?

    var body: some View {
        let entry = opened.flatMap { id in store.history.first { $0.id == id } }
        ListDetailColumns(opened: entry?.id) {
            HistoryList(selection: $opened)
                .awayStrip()
        } detail: {
            if let entry {
                HistoryDetailScreen(entry: entry)
                    // Each entry has its own page: what the one before it showed is not carried over.
                    .id(entry.id)
            } else {
                DetailPlaceholder(
                    title: "Select an entry", symbol: "clock",
                    message: "Pick one from the list to see what was asked and how you answered."
                )
            }
        }
        // An entry that was deleted (or the history that was cleared) is no longer the one that is open.
        .onChange(of: entry == nil, initial: true) { _, gone in
            if gone, opened != nil { opened = nil }
        }
    }
}

private struct HistoryList: View {
    @Environment(AppStore.self) private var store
    /// Set where the list is the left column of two: a row is picked, not pushed.
    var selection: Binding<String?>?
    @State private var query = ""
    @State private var confirmClear = false
    @State private var referenceDate = Date()

    var body: some View {
        let entries = filtered
        let isSidebar = selection != nil
        List {
            ForEach(Array(entries.enumerated()), id: \.element.id) { index, entry in
                let isPicked = selection?.wrappedValue == entry.id
                let nextIsPicked = index + 1 < entries.count && selection?.wrappedValue == entries[index + 1].id
                let showsSeparator = isSidebar && index + 1 < entries.count && !isPicked && !nextIsPicked
                row(entry, picked: isPicked, showsSeparator: showsSeparator, formerName: formerName(for: entry))
                    .swipeActions {
                        Button("Delete", role: .destructive) { Task { await store.deleteHistory(id: entry.id) } }
                    }
                    .accessibilityIdentifier("history-row-\(entry.request.id)")
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(isSidebar ? .hidden : .automatic)
        .emptyState {
            if store.history.isEmpty {
                ContentUnavailableView("No history yet", systemImage: "clock", description: Text("Requests you answer or cancel are listed here. They stay on this phone only."))
            } else if entries.isEmpty {
                ContentUnavailableView.search(text: query)
            }
        }
        .searchable(text: $query, prompt: "Search history")
        .navigationTitle("History")
        .toolbar {
            if !store.history.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        Button("Clear history", systemImage: "trash", role: .destructive) { confirmClear = true }
                    } label: {
                        Image(systemName: "ellipsis.circle")
                    }
                }
            }
        }
        .confirmationDialog("Clear the whole history?", isPresented: $confirmClear, titleVisibility: .visible) {
            Button("Clear history", role: .destructive) { Task { await store.clearHistory() } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This cannot be undone. Nothing is removed from your Macs.")
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.significantTimeChangeNotification)) { _ in
            referenceDate = Date()
        }
    }

    @ViewBuilder
    private func row(_ entry: HistoryEntry, picked: Bool, showsSeparator: Bool, formerName: String?) -> some View {
        if let selection {
            HistoryRow(entry: entry, now: referenceDate, formerName: formerName)
                .pickable(
                    picked: picked,
                    card: .sidebar,
                    showsSeparator: showsSeparator,
                    separatorLeadingOffset: SidebarRowMetrics.historySeparatorLeadingOffset
                ) {
                    selection.wrappedValue = entry.id
                }
                .sessionMarkMenu(SessionMarkTarget(history: entry))
        } else {
            NavigationLink(value: entry.id) { HistoryRow(entry: entry, now: referenceDate, formerName: formerName) }
                .sessionMarkMenu(SessionMarkTarget(history: entry))
        }
    }

    private var searchedText: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// A request is found by what it carries, and by a title its session had when it was asked
    /// (docs/specs/session-title-sync.md §7.5), for the sessions the phone was told the titles of.
    private var filtered: [HistoryEntry] {
        let text = searchedText
        guard !text.isEmpty else { return store.history }
        return store.history.filter {
            $0.searchText.localizedCaseInsensitiveContains(text) || store.formerTitle(of: $0, matching: text) != nil
        }
    }

    /// The name that made a row a hit when nothing the request carries did.
    private func formerName(for entry: HistoryEntry) -> String? {
        let text = searchedText
        guard !text.isEmpty, !entry.searchText.localizedCaseInsensitiveContains(text) else { return nil }
        return store.formerTitle(of: entry, matching: text)
    }
}

extension HistoryEntry {
    /// Everything a search should look through.
    var searchText: String {
        var parts = [request.agent.label, request.project.name, macName]
        if let sessionTitle { parts.append(sessionTitle) }
        if let ask {
            parts.append(ask.message.text)
            for question in ask.questions {
                parts.append(question.text)
                parts.append(contentsOf: question.options.map(\.text))
            }
        }
        if let confirm = request.confirm {
            parts.append(confirm.title)
            parts.append(confirm.detail.summary)
        }
        parts.append(contentsOf: answers.compactMap(\.text))
        if let confirmChoice { parts.append(confirmChoice) }
        if let confirmInput { parts.append(confirmInput) }
        return parts.joined(separator: "\n")
    }

    var ask: AskView? { request.ask }

    /// Title of the Agent session that asked, when the Mac told one.
    var sessionTitle: String? { SessionTitle.clean(request.sessionTitle) }
}

private struct HistoryRow: View {
    let entry: HistoryEntry
    let now: Date
    /// The earlier title of the session that a search matched, shown under the row.
    var formerName: String?
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(AppStore.self) private var store

    var body: some View {
        let isNote = entry.ask?.isNote == true
        let title = entry.sessionTitle ?? entry.request.agent.label
        let timestamp = HistoryTimestamp.format(entry.finishedAt, now: now)
        let mark = store.mark(of: entry)
        HStack(alignment: .top, spacing: 12) {
            AgentBadge(
                agent: entry.request.agent, size: 34, spoken: entry.sessionTitle != nil, mark: mark,
                cutout: Color(.secondarySystemGroupedBackground)
            )
            VStack(alignment: .leading, spacing: 4) {
                if dynamicTypeSize.isAccessibilitySize {
                    VStack(alignment: .leading, spacing: 2) {
                        // As in the inbox: the session's title leads, the logo tells the Agent.
                        Text(verbatim: title)
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(2)
                        Text(verbatim: timestamp)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                } else {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        // As in the inbox: the session's title leads, the logo tells the Agent.
                        Text(verbatim: title)
                            .font(.subheadline.weight(.semibold))
                            .lineLimit(1)
                        if let mark { MarkLabelPill(mark: mark) }
                        Spacer(minLength: 6)
                        Text(verbatim: timestamp)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                }
                if !entry.request.project.name.isEmpty {
                    Text(verbatim: entry.request.project.name)
                        .font(.footnote)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Text(entry.headline)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(isNote ? 1 : 2)
                if let formerName {
                    Text("Former name: \(formerName)")
                        .font(.footnote)
                        .foregroundStyle(.tint)
                        .lineLimit(1)
                        .accessibilityIdentifier("history-former-name")
                }
                FlowLayout(spacing: 6, lineSpacing: 4) {
                    Chip(
                        verbatim: entry.outcome.title(by: entry.by),
                        systemImage: entry.outcome.symbol,
                        tint: entry.outcome.color
                    )
                    if let ask = entry.ask, ask.isNote {
                        ask.noteChip
                    }
                }
            }
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}
