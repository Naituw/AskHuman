import SwiftUI
import AHCore
import AHProtocol
import AHStore

// The session a row of a list stands for, as the mark editor takes it (docs/specs/session-marks.md §6), and the context menu
// every such row offers.

extension SessionMarkTarget {
    init(agent item: AgentItem) {
        self.init(
            macId: item.macId, macName: item.macName, agentKey: item.view.key, agent: item.badgeAgent, title: item.view.title
        )
    }

    /// The session that asked a request; `nil` for one that names none (the Mac sends the key with the full request).
    init?(request item: InboxItem) {
        guard let key = item.view?.agentKey, !key.isEmpty else { return nil }
        self.init(macId: item.macId, macName: item.macName, agentKey: key, agent: item.summary.agent, title: item.sessionTitle)
    }

    init?(history entry: HistoryEntry) {
        guard let key = entry.request.agentKey, !key.isEmpty else { return nil }
        self.init(
            macId: entry.macId, macName: entry.macName, agentKey: key, agent: entry.request.agent,
            title: SessionTitle.clean(entry.request.sessionTitle)
        )
    }

    init?(detail: SessionInfoDetail, currentTitle: String? = nil) {
        guard let key = detail.agentKey, !key.isEmpty else { return nil }
        self.init(
            macId: detail.macId, macName: detail.macName, agentKey: key, agent: detail.agent,
            title: currentTitle ?? detail.sessionTitle
        )
    }
}

/// The entries a session's menu offers for its mark and title: open the editor, and clear the mark. A session the Mac
/// cannot change from here still gets the entry, disabled and saying why, so a tap or long press never answers with nothing.
struct SessionMarkMenuContent: View {
    let target: SessionMarkTarget?
    /// Custom editor presentation hook (used by `SessionInfoSheet` to dismiss itself before opening the root editor sheet).
    var onEdit: ((SessionMarkTarget) -> Void)? = nil
    /// Custom error surface when clearing fails inside a presented sheet (where the root banner sits behind the sheet).
    var onClearError: ((String) -> Void)? = nil
    @Environment(AppStore.self) private var store

    var body: some View {
        if let target {
            if let block = store.sessionEditBlock(macId: target.macId) {
                Button {} label: { Label(block.menuTitle, systemImage: "tag.slash") }
                    .disabled(true)
            } else {
                Button {
                    if let onEdit { onEdit(target) } else { store.markEditor = target }
                } label: { Label("Edit Mark and Title…", systemImage: "tag") }
                if store.mark(macId: target.macId, agentKey: target.agentKey) != nil {
                    Button(role: .destructive) {
                        clear(target)
                    } label: { Label("Clear Mark", systemImage: "tag.slash") }
                }
            }
        } else {
            Button {} label: { Label("This request has no Agent session to mark", systemImage: "tag.slash") }
                .disabled(true)
        }
    }

    private func clear(_ target: SessionMarkTarget) {
        Task {
            do {
                try await store.setMark(nil, macId: target.macId, agentKey: target.agentKey)
            } catch {
                if let onClearError {
                    onClearError(error.markEditMessage)
                } else {
                    store.show(Banner(kind: .warning, title: String(localized: "The mark could not be cleared"), subtitle: error.markEditMessage))
                }
            }
        }
    }
}

/// Tappable avatar opening the lightweight session mark/title menu without adding extra visual chrome.
struct SessionMarkAvatarMenu: View {
    let agent: AgentRef
    let size: CGFloat
    let mark: MarkView?
    let cutout: Color
    let target: SessionMarkTarget?
    let accessibilityIdentifier: String
    var onEdit: ((SessionMarkTarget) -> Void)? = nil
    var onClearError: ((String) -> Void)? = nil

    var body: some View {
        Menu {
            SessionMarkMenuContent(target: target, onEdit: onEdit, onClearError: onClearError)
        } label: {
            AgentBadge(agent: agent, size: size, mark: mark, cutout: cutout)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Edit Mark and Title")
        .accessibilityIdentifier(accessibilityIdentifier)
    }
}

/// Tappable mark label pill opening the same lightweight session mark/title menu as the avatar.
struct SessionMarkPillMenu: View {
    let mark: MarkView
    let target: SessionMarkTarget?
    var onEdit: ((SessionMarkTarget) -> Void)? = nil
    var onClearError: ((String) -> Void)? = nil

    var body: some View {
        if let label = mark.spokenLabel {
            Menu {
                SessionMarkMenuContent(target: target, onEdit: onEdit, onClearError: onClearError)
            } label: {
                MarkLabelPill(mark: mark)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(label)
        }
    }
}

extension View {
    /// Gives a row the context menu of the mark and title editor. A row that cannot name its session yet (a request whose
    /// full view has not arrived) passes `hidden`, and offers no menu.
    @ViewBuilder
    func sessionMarkMenu(_ target: SessionMarkTarget?, hidden: Bool = false) -> some View {
        if hidden {
            self
        } else {
            contextMenu { SessionMarkMenuContent(target: target) }
        }
    }
}

extension SessionEditBlock {
    /// What a disabled menu entry says: a menu shows two lines at most, and the row it belongs to already shows the Mac, so
    /// it is the short form of `reason` without the Mac's name.
    var menuTitle: String {
        switch self {
        case .unknownMac: String(localized: "This computer is no longer paired")
        case .tooOld: String(localized: "Update AskHuman on the computer to edit marks and titles")
        case .offline: String(localized: "Marks can’t be edited while the computer is offline")
        }
    }

    /// The whole explanation, for a place that has room for it.
    func reason(macName: String) -> String {
        switch self {
        case .unknownMac: String(localized: "\(macName) is no longer paired, so its session marks and titles cannot be changed.")
        case .tooOld: String(localized: "\(macName) runs an older AskHuman. Update it to change its session marks and titles from here.")
        case .offline: String(localized: "\(macName) is offline. Its session marks and titles can be changed once it is back online.")
        }
    }
}

extension Error {
    /// What the editor says when the Mac did not take a mark or a title.
    var markEditMessage: String {
        guard let error = self as? BackendError else { return localizedDescription }
        switch error {
        case .rejected("unsupported"): return String(localized: "This computer runs an older version of AskHuman that cannot change marks or titles.")
        case .timedOut: return String(localized: "The computer did not answer in time. Check that it is online and try again.")
        default: return userMessage
        }
    }
}
