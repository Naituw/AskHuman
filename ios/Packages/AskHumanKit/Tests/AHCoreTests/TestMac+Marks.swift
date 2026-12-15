import Foundation
@testable import AHProtocol

// The Mac's side of session marks (docs/specs/session-marks.md §4): it keeps a table, sends it to a phone that announced
// `sessionMarks`, takes `session.edit` and answers it.

extension TestMac {
    func sendMarksState(to phoneId: String) async {
        let state = lock.withLock { MarksState(rev: marksRev, marks: marks) }
        await sendDown(state, to: phoneId)
    }

    func handleSessionEdit(_ plain: Plain, from phoneId: String) async {
        guard let edit = try? plain.body(as: SessionEdit.self) else { return }
        guard answersSessionEdits else { return }
        if let reason = refusesSessionEdits {
            await sendDown(
                SessionEditResult(clientMsgId: edit.clientMsgId, agentKey: edit.agentKey, op: edit.op, ok: false, error: reason),
                to: phoneId
            )
            return
        }
        switch edit.op {
        case .setMark:
            lock.withLock {
                marks.removeAll { $0.key == edit.agentKey }
                if let mark = edit.mark {
                    marks.append(MarkEntry(
                        key: edit.agentKey, glyph: mark.glyph, color: mark.color, label: mark.label, updatedAtMs: UInt64(clock.nowMs())
                    ))
                }
                marksRev += 1
            }
            await sendDown(
                SessionEditResult(clientMsgId: edit.clientMsgId, agentKey: edit.agentKey, op: .setMark, ok: true, mark: edit.mark),
                to: phoneId
            )
            for phone in pairedPhones { await sendMarksState(to: phone) }
        case .setTitle:
            let title = edit.title ?? ""
            await sendDown(
                SessionEditResult(
                    clientMsgId: edit.clientMsgId, agentKey: edit.agentKey, op: .setTitle, ok: true,
                    title: SessionTitleView(title: title, layers: [SessionTitleLayer(id: "askhuman", state: "done", detail: "saved")])
                ),
                to: phoneId
            )
        }
    }

    /// Changes the table on the Mac's own (as the desktop does) and tells every paired phone.
    func changeMarks(_ change: (inout [MarkEntry]) -> Void) async {
        lock.withLock {
            change(&marks)
            marksRev += 1
        }
        for phone in pairedPhones { await sendMarksState(to: phone) }
    }
}
