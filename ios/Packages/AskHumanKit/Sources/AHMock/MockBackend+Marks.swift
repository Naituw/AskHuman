import Foundation
import AHProtocol
import AHCore

// Marks and titles of sessions, as a Mac that owns them takes the edits of a phone (docs/specs/session-marks.md §4).

extension MockBackend {
    /// Makes the next session edit be refused with this reason, as a Mac would; `nil` takes it back.
    public func setFailNextSessionEdit(_ reason: String?) {
        failNextSessionEdit = reason
    }

    public func editSessionMark(macId: String, agentKey: String, mark: MarkView?) async throws -> MarkView? {
        try requireMarksMac(macId)
        sessionEditCalls.append(SessionEditCall(macId: macId, agentKey: agentKey, mark: mark, title: nil))
        await pause(0.2)
        if let reason = failNextSessionEdit {
            failNextSessionEdit = nil
            throw BackendError.rejected(reason)
        }
        var stored: MarkView?
        if let mark {
            // The Mac checks what it is sent before it keeps it.
            guard SessionMarkRules.isColor(mark.color) else { throw BackendError.rejected("the colour is not one of the marks' colours") }
            guard let glyph = SessionMarkRules.normalizeGlyph(mark.glyph) else {
                throw BackendError.rejected("the glyph is not one character")
            }
            guard let label = SessionMarkRules.normalizeLabel(mark.label) else { throw BackendError.rejected("the label is not valid") }
            stored = MarkView(glyph: glyph, color: mark.color, label: label)
        }
        var entries = state.marks.entries(macId: macId).filter { $0.key != agentKey }
        if let stored {
            entries.append(MarkEntry(
                key: agentKey, glyph: stored.glyph, color: stored.color, label: stored.label, updatedAtMs: UInt64(MockData.ms(now()))
            ))
        }
        state.marks.set(macId: macId, entries: entries)
        publish()
        return stored
    }

    public func editSessionTitle(macId: String, agentKey: String, title: String) async throws -> SessionTitleView {
        try requireMarksMac(macId)
        sessionEditCalls.append(SessionEditCall(macId: macId, agentKey: agentKey, mark: nil, title: title))
        await pause(0.2)
        if let reason = failNextSessionEdit {
            failNextSessionEdit = nil
            throw BackendError.rejected(reason)
        }
        let cleaned = title.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        guard !cleaned.isEmpty else { throw BackendError.rejected("the title is empty") }
        for index in state.agents.indices where state.agents[index].macId == macId && state.agents[index].view.key == agentKey {
            state.agents[index].view.title = cleaned
        }
        publish()
        return SessionTitleView(title: cleaned, layers: [
            SessionTitleLayer(id: "askhuman", state: "done", detail: "saved"),
            SessionTitleLayer(id: "terminal", state: "skipped", detail: "the Agent is not running"),
            SessionTitleLayer(id: "native", state: "queued", detail: "the Agent takes it up by itself", level: "later"),
        ])
    }

    private func requireMarksMac(_ macId: String) throws {
        guard let mac = state.macs.first(where: { $0.id == macId }), mac.link == .online, !unreachable.contains(macId) else {
            throw BackendError.macOffline
        }
        guard mac.caps.sessionMarks else { throw BackendError.rejected("unsupported") }
    }
}
