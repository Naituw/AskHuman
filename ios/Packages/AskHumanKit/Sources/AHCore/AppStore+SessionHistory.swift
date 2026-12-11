import Foundation
import AHProtocol
import AHStore

extension AppStore {
    /// Whether the request page can show the earlier exchanges of its session (docs/specs/ios-session-history.md
    /// §7.1): the request names a real Agent session, the Mac can read it back, and the full request is here (the
    /// inbox summary has no session key, so a page built from a summary alone has no history yet).
    public func sessionHistoryAvailable(for item: InboxItem) -> Bool {
        guard let key = item.view?.agentKey, !key.isEmpty else { return false }
        return state.macs.first { $0.id == item.macId }?.caps.sessionHistory == true
    }

    /// A thread for the request page to hold, `nil` when this request has no history to show. Not cached here:
    /// the page owns the thread, and leaving the page drops it.
    public func makeSessionThread(for item: InboxItem) -> SessionThread? {
        guard sessionHistoryAvailable(for: item), let key = item.view?.agentKey else { return nil }
        let backend = backend
        let macId = item.macId
        return SessionThread(anchorMs: item.summary.createdAt) { beforeMs, beforeId, limit in
            try await backend.sessionHistory(macId: macId, agentKey: key, beforeMs: beforeMs, beforeId: beforeId, limit: limit)
        }
    }

    // MARK: title history (docs/specs/session-title-sync.md §7.5)

    /// The titles the session has had, as a Mac last told them, `nil` before the phone was told any.
    public func titleTimeline(macId: String, agentKey: String?) -> SessionTitleTimeline? {
        guard let agentKey, !agentKey.isEmpty else { return nil }
        return titleTimelines[LocalStore.titleTimelineKey(macId: macId, agentKey: agentKey)]
    }

    /// Asks the Mac for the titles of a session, with a page that has no exchanges in it (a cursor of 1 ms is below
    /// every one), and keeps what it says. `nil` is every way of not getting them: the Mac is offline, is older, does not
    /// answer in time, or the session has had a single title. A title list the phone already holds stays.
    @discardableResult
    public func refreshTitleTimeline(macId: String, agentKey: String?) async -> SessionTitleTimeline? {
        guard let agentKey, !agentKey.isEmpty,
              state.macs.first(where: { $0.id == macId })?.caps.sessionHistory == true,
              let page = try? await backend.sessionHistory(macId: macId, agentKey: agentKey, beforeMs: 1, beforeId: nil, limit: 1)
        else { return titleTimeline(macId: macId, agentKey: agentKey) }
        let timeline = SessionTitleTimeline(page.titleHistory)
        guard timeline.hasHistory else { return titleTimeline(macId: macId, agentKey: agentKey) }
        titleTimelines[LocalStore.titleTimelineKey(macId: macId, agentKey: agentKey)] = timeline
        return timeline
    }

    /// The title the request's session had when it was asked, if that is a name the session no longer goes by and holds
    /// `query`: the reason a History search found a request whose own words do not have it.
    public func formerTitle(of entry: HistoryEntry, matching query: String) -> String? {
        guard let timeline = titleTimeline(macId: entry.macId, agentKey: entry.request.agentKey) else { return nil }
        return timeline.formerTitle(at: entry.request.createdAt, snapshot: SessionTitle.clean(entry.request.sessionTitle), matching: query)
    }

    /// What the Mac still has of a finished request's exchange, pictures included (docs/specs/ios-history-pictures.md
    /// HP9), for the detail page of the History tab. `nil` is every way of not getting it: the Mac is offline, is older,
    /// has forgotten the request, or does not answer in time. The page is then what it was before the pictures, so none
    /// of them is an error to show.
    public func historyExchange(for entry: HistoryEntry) async -> SessionExchange? {
        guard state.macs.first(where: { $0.id == entry.macId })?.caps.historyPictures == true else { return nil }
        return try? await backend.sessionExchange(macId: entry.macId, id: entry.request.id)
    }
}
