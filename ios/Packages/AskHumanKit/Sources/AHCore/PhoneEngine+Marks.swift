import Foundation
import AHProtocol

// Marks and titles of the sessions of the Macs (docs/specs/session-marks.md §4). The Mac that owns a session is the only
// writer of its mark and title: the phone shows the table each Mac sent (`onMarksState`, in `PhoneEngine+Sync.swift`) and
// asks that Mac to change it. The Mac answers with `session.edit.result`, which waits in the same mailboxes as the todo
// writes, so a dropped link, an offline Mac and a removed pairing fail it without a mechanism of its own. What the screens
// show is not the answer but what follows it: the new table (`marks.state`) and the new title (the agents stream).

extension PhoneEngine {
    static func sessionEditKey(_ clientMsgId: String) -> String { "e|" + clientMsgId }

    func onSessionEditResult(_ macId: String, _ result: SessionEditResult) {
        deliverTodo(.sessionEdit(result), key: Self.sessionEditKey(result.clientMsgId), from: macId)
    }

    public func editSessionMark(macId: String, agentKey: String, mark: MarkView?) async throws -> MarkView? {
        let result = try await sessionEdit(
            macId: macId, SessionEdit(clientMsgId: Bytes.newMsgId(), agentKey: agentKey, op: .setMark, mark: mark)
        )
        return result.mark
    }

    public func editSessionTitle(macId: String, agentKey: String, title: String) async throws -> SessionTitleView {
        let result = try await sessionEdit(
            macId: macId, SessionEdit(clientMsgId: Bytes.newMsgId(), agentKey: agentKey, op: .setTitle, title: title)
        )
        guard let stored = result.title else { throw BackendError.invalid("reply") }
        return stored
    }

    /// Sends one edit and waits for the Mac's verdict. A refusal throws `.rejected` with the Mac's reason; the lack of an
    /// answer throws `.timedOut`, and the edit may then have happened (setting the same mark or title again is safe).
    private func sessionEdit(macId: String, _ message: SessionEdit) async throws -> SessionEditResult {
        let reply = try await todoRequest(
            message, macId: macId, key: Self.sessionEditKey(message.clientMsgId), timeout: Self.todoWriteTimeout,
            supported: { $0.sessionMarks }
        )
        guard case .sessionEdit(let result) = reply, result.agentKey == message.agentKey, result.op == message.op else {
            throw BackendError.invalid("reply")
        }
        guard result.ok else { throw BackendError.rejected(result.error ?? String(localized: "The computer refused the change.")) }
        return result
    }
}
