import XCTest
@testable import AHCore
import AHProtocol
import AHMock

/// A note with an independently chosen wire timestamp, request ID and session.
func groupNote(
    _ id: String, at createdAt: Int64 = 0, macId: String = "home", projectKey: String = "repo",
    agentKey: String? = "codex:session"
) -> InboxItem {
    let agent = AgentRef(kind: "display-kind", label: "Agent")
    let project = ProjectRef(key: projectKey, name: "Project")
    let text = "Message \(id)"
    let view = RequestView(
        id: id, kind: "ask", createdAt: createdAt, agent: agent, project: project, agentKey: agentKey,
        source: "test", contentHash: id, ask: AskView(
            isMarkdown: true, message: MessageView(text: text, files: []), questions: [question("", "Received")],
            selectOnly: true, single: true, isNote: true
        )
    )
    let summary = RequestSummary(
        id: id, kind: view.kind, project: project, agent: agent, createdAt: createdAt, preview: text,
        contentHash: id, size: 10
    )
    return InboxItem(
        macId: macId, macName: macId, requestId: id, summary: summary, view: view,
        receivedAt: Date(timeIntervalSince1970: 0), unread: false, state: .pending
    )
}

final class RequestPageRowTests: XCTestCase {
    func testFoldedReportTagsCountOnlyTheirOwnKindOfNote() throws {
        typealias Tag = RequestPageRow.FoldedTag
        let cases: [(reports: Int, notes: Int, question: Bool, reportTag: Tag?, noteTag: Tag?)] = [
            (0, 2, false, nil, nil), (0, 1, true, nil, nil),
            (2, 0, false, .reports(2), nil),
            (1, 1, false, .report, .note), (1, 2, false, .report, .notes(2)),
            (1, 0, true, .addedReports(1), nil), (2, 0, true, .addedReports(2), nil),
            (1, 1, true, .addedReports(1), .addedNotes(1)), (2, 3, true, .addedReports(2), .addedNotes(3))
        ]
        for entry in cases {
            var items = (0..<(entry.reports + entry.notes)).map { index in
                var note = groupNote("n\(index)", at: Int64(index))
                note.view!.ask!.awayReport = index < entry.reports
                return note
            }
            if entry.question { items.append(pageQuestion("q", at: 10)) }
            let rows = projectRequestPages(items) { _ in false }.rows
            XCTAssertEqual(rows.count, 1)
            let row = try XCTUnwrap(rows.first)
            XCTAssertEqual(row.notes.count, entry.notes + entry.reports)
            XCTAssertEqual(row.reportCount, entry.reports)
            XCTAssertEqual(row.reportTags?.report, entry.reportTag)
            XCTAssertEqual(row.reportTags?.notes, entry.noteTag)
        }
    }

    func testNotesOnlyRowsMatchFrozenOracle() {
        func permutations(_ items: [InboxItem]) -> [[InboxItem]] {
            if items.isEmpty { return [[]] }
            return items.indices.flatMap { index in
                var rest = items
                let first = rest.remove(at: index)
                return permutations(rest).map { [first] + $0 }
            }
        }

        var count = 0
        for time in [Int64(1), 2] {
            var old = groupNote("a", at: 1, agentKey: "codex:remote:session")
            old.state = .failed(clientMsgId: "a", reason: "needsWake")
            old.unread = true
            var new = groupNote("b", at: time, agentKey: "codex:remote:session")
            new.state = .sending(clientMsgId: "b", since: new.receivedAt)
            var question = groupNote("q", at: time, agentKey: "codex:another:session")
            question.view?.ask?.isNote = false
            let otherMac = groupNote("a", at: time, macId: "office", agentKey: "codex:remote:session")
            let otherSession = groupNote("c", at: 1, agentKey: "codex:remote:other")
            var incomplete = groupNote("missing", at: time)
            incomplete.view = nil
            for order in permutations([old, new, question, otherMac, otherSession, incomplete]) {
                for drafts: Set<String> in [[], [old.id], [new.id], [otherMac.id, question.id]] {
                    let expected = NotesPageOracle.project(order) { drafts.contains($0.id) }
                    let actual = NotesPageOracle.Projection(projectRequestPages(order) { drafts.contains($0.id) })
                    XCTAssertEqual(actual, expected, "order \(order.map(\.id)), drafts \(drafts)")
                    count += 1
                }
            }
        }
        XCTAssertEqual(count, 5_760)
    }

    func testKeyUsesTheKindAndEntireSessionFromTheFullRequest() throws {
        let item = groupNote("note", agentKey: "codex:remote:session")
        let key = try XCTUnwrap(RequestSessionKey(item))
        XCTAssertEqual(key.macId, item.macId)
        XCTAssertEqual(key.projectKey, item.summary.project.key)
        XCTAssertEqual(key.agentKind, "codex")
        XCTAssertEqual(key.sessionId, "remote:session")
    }

    func testAnIncompleteKeyCannotGroupANote() {
        let incomplete: [String?] = [nil, "", "codex", ":session", " \t:session", "codex:", "codex: \n"]
        for key in incomplete {
            XCTAssertNil(RequestSessionKey(groupNote("note", agentKey: key)), String(describing: key))
        }
        var noProject = groupNote("note")
        noProject.summary.project.key = " \n"
        XCTAssertNil(RequestSessionKey(noProject))
    }

    func testMacProjectAndAgentEachScopeTheSessionID() throws {
        let items = [
            groupNote("a"), groupNote("a", macId: "office"), groupNote("b", projectKey: "other"),
            groupNote("c", agentKey: "claude:session"), groupNote("d", agentKey: "codex:other")
        ]
        let keys = try items.map { try XCTUnwrap(RequestSessionKey($0)) }
        XCTAssertEqual(Set(keys).count, items.count)
        XCTAssertEqual(projectRequestPages(items) { _ in false }.rows.map(\.id), items.map(\.id))
    }

    func testTheSecondNoteFoldsAcrossAnUnrelatedQuestionAtTheOldestNotesPosition() throws {
        let older = groupNote("older", at: 1)
        var question = groupNote("question", at: 2, agentKey: "codex:other")
        question.view?.ask?.isNote = false
        let newer = groupNote("newer", at: 3)

        let single = try XCTUnwrap(projectRequestPages([older]) { _ in false }.rows.first)
        XCTAssertFalse(single.isGroup)
        XCTAssertEqual(single.count, 1)
        XCTAssertEqual(single.anchor, single.newest)
        let section = projectRequestPages([newer, question, older]) { _ in false }
        XCTAssertEqual(section.rows.map(\.id), [question.id, older.id])
        let row = try XCTUnwrap(section.rowByMemberID[newer.id])
        XCTAssertEqual(section.rowByMemberID[older.id], row)
        XCTAssertEqual(section.rowByMemberID[question.id]?.members, [question])
        XCTAssertNil(section.rowByMemberID["home/missing"])
        XCTAssertTrue(row.isGroup)
        XCTAssertEqual(row.count, 2)
        XCTAssertEqual(row.members, [older, newer])
        XCTAssertEqual(row.anchor, older)
        XCTAssertEqual(row.newest.summary.preview, newer.summary.preview)
    }

    func testTiedTimestampsUseRequestIDForBothTheAnchorAndThePreview() throws {
        let a = groupNote("a"), b = groupNote("b"), c = groupNote("c")
        let other = groupNote("other", agentKey: nil)
        let section = projectRequestPages([b, a, other, c]) { _ in false }
        XCTAssertEqual(section.rows.map(\.id), [a.id, other.id])
        let row = try XCTUnwrap(section.rows.first)
        XCTAssertEqual(row.members, [a, b, c])
        XCTAssertEqual(row.newest, c)
    }

    func testASingleQuestionAndRequestsWithoutIdentityEachKeepTheirOwnRow() {
        var question = groupNote("question")
        question.view?.ask?.isNote = false
        var confirm = groupNote("confirm")
        confirm.summary.kind = "confirm"
        confirm.view = MockData.sessionHistoryConfirm(id: "confirm", key: "codex:session")
        var summary = groupNote("summary")
        summary.view = nil
        let items = [question, confirm, summary, groupNote("missing", agentKey: nil), groupNote("blank", agentKey: "")]
        XCTAssertEqual(RequestSessionKey(question)?.sessionId, "session")
        XCTAssertTrue(items.dropFirst().allSatisfy { RequestSessionKey($0) == nil })
        XCTAssertEqual(projectRequestPages(items) { _ in false }.rows.map(\.members), items.map { [$0] })
    }

    func testRowFlagsIncludeEveryMemberAndStayWithinTheirRow() throws {
        let older = groupNote("old", at: 1)
        var sending = groupNote("sending", at: 2)
        sending.state = .sending(clientMsgId: "sent", since: sending.receivedAt)
        var failed = groupNote("failed", at: 3)
        failed.state = .failed(clientMsgId: "refused", reason: "timeout")
        failed.unread = true
        let newer = groupNote("new", at: 4)
        let other = groupNote("other", at: 5, agentKey: "codex:other")
        let section = projectRequestPages([other, newer, failed, sending, older]) { $0.id == sending.id }
        let row = try XCTUnwrap(section.rowByMemberID[older.id])
        XCTAssertTrue(row.unread)
        XCTAssertTrue(row.hasDraft)
        XCTAssertTrue(row.isSending)
        XCTAssertTrue(row.hasFailure)
        let single = try XCTUnwrap(section.rowByMemberID[other.id])
        XCTAssertFalse(single.unread)
        XCTAssertFalse(single.hasDraft)
        XCTAssertFalse(single.isSending)
        XCTAssertFalse(single.hasFailure)
    }

    func testAReplyTheMacRefusedIsNotAFailureOfTheRow() throws {
        var wake = groupNote("wake", at: 1)
        wake.state = .failed(clientMsgId: "refused", reason: "needsWake")
        var unavailable = groupNote("unavailable", at: 2)
        unavailable.state = .failed(clientMsgId: "refused", reason: "unavailable")
        let row = try XCTUnwrap(projectRequestPages([unavailable, wake]) { _ in false }.rows.first)
        XCTAssertNotNil(wake.noteReplyRejection)
        XCTAssertFalse(row.hasFailure, "the card says so itself, as a single note's row does")
        var lost = groupNote("lost", at: 3)
        lost.state = .failed(clientMsgId: "lost", reason: "timeout")
        XCTAssertTrue(try XCTUnwrap(projectRequestPages([lost, wake]) { _ in false }.rows.first).hasFailure)
    }
}
