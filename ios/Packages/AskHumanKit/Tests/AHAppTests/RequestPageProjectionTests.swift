import XCTest
import AHProtocol
@testable import AHCore

func pageQuestion(
    _ id: String, at: Int64, macId: String = "home", agentKey: String? = "codex:session"
) -> InboxItem {
    var item = groupNote(id, at: at, macId: macId, agentKey: agentKey)
    item.view?.ask?.isNote = false
    return item
}

final class RequestPageProjectionTests: XCTestCase {
    func testQuestionFirstOwnsNoLaterNotesOrTheirRowMarks() throws {
        var q = pageQuestion("q", at: 1)
        q.state = .sending(clientMsgId: "question-send", since: q.receivedAt)
        q.unread = true
        let first = groupNote("first", at: 2)
        let other = groupNote("other", at: 3, agentKey: "codex:other")
        let last = groupNote("last", at: 4)
        let projection = projectRequestPages([last, other, first, q]) { $0.id == q.id }
        XCTAssertEqual(projection.rows.map(\.id), [other.id, first.id, q.id])
        let row = try XCTUnwrap(projection.rowByMemberID[first.id])
        XCTAssertEqual(row.members, [first, last])
        XCTAssertEqual(row.placementAnchor, first)
        XCTAssertEqual(row.displayed, last)
        XCTAssertEqual(row.representative, first)
        XCTAssertFalse(row.isSending || row.unread || row.hasDraft)
        let separate = try XCTUnwrap(projection.rowByMemberID[q.id])
        XCTAssertEqual(separate.members, [q])
        XCTAssertTrue(separate.isSending && separate.unread && separate.hasDraft)
    }

    func testOlderPeerCutsAtTimestampAndBreaksTiesByRequestID() {
        let a = groupNote("a", at: 1), b = groupNote("b", at: 1)
        for (id, time, older) in [("q", Int64(2), [a, b]), ("0", 1, []), ("aa", 1, [a]), ("z", 1, [a, b])] {
            let q = pageQuestion(id, at: time)
            for order in [[q, b, a], [a, b, q]] {
                let projection = projectRequestPages(order) { _ in false }
                XCTAssertEqual(projection.rowByMemberID[q.id]?.members, older + [q])
                let later = [a, b].filter { !older.contains($0) }
                for item in later { XCTAssertEqual(projection.rowByMemberID[item.id]?.members, later) }
            }
        }
    }

    func testRegistryCutAndWholeSessionClockFallbackInEveryArrivalOrder() throws {
        var directory = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { directory.deleteLastPathComponent() }
        let data = try Data(contentsOf: directory.appendingPathComponent("Fixtures/wire-v1/messages.json"))
        let fixture = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let samples = try XCTUnwrap(fixture["samples"] as? [[String: Any]]).filter {
            ($0["name"] as? String)?.hasPrefix("page-order-") == true
        }
        let views = try samples.map { sample in
            try JSONDecoder().decode(RequestFull.self, from: JSONSerialization.data(withJSONObject: sample["body"]!)).request
        }
        let items = views.map { view in
            var item = groupNote(view.id, at: view.createdAt, agentKey: view.agentKey)
            item.view = view
            return item
        }
        func verify(_ ordered: [InboxItem], _ prefix: [String], _ suffix: [String]) {
            let expected = [prefix, suffix]
            func permute(_ placed: [InboxItem], _ remaining: [InboxItem]) {
                if remaining.isEmpty {
                    let projection = projectRequestPages(placed) { _ in false }
                    XCTAssertEqual(projection.rows.map { $0.anchor.requestId },
                                   placed.map(\.requestId).filter { $0 == prefix.first || $0 == suffix.first })
                    for item in placed {
                        XCTAssertEqual(projection.rowByMemberID[item.id]?.members.map(\.requestId),
                                       expected.first { $0.contains(item.requestId) })
                    }
                    return
                }
                for index in remaining.indices {
                    var rest = remaining
                    let item = rest.remove(at: index)
                    permute(placed + [item], rest)
                }
            }
            permute([], ordered)
        }
        let order = try XCTUnwrap(fixture["pageOrder"] as? [String: [[String]]])
        let modern = try XCTUnwrap(order["sequence"]), legacy = try XCTUnwrap(order["legacy"])
        XCTAssertEqual(items.count, 6)
        verify(items.filter { $0.view!.sequence != nil }, modern[0], modern[1])
        verify(items, legacy[0], legacy[1])
    }

    func testFullSessionSuffixAndMacAreBothPartOfTheIdentity() {
        let n1 = groupNote("n", at: 1, agentKey: "codex:remote:session")
        let n2 = groupNote("n", at: 1, macId: "office", agentKey: "codex:remote:session")
        let n3 = groupNote("n3", at: 1, agentKey: "codex:remote:other")
        let q1 = pageQuestion("q", at: 2, agentKey: "codex:remote:session")
        let q2 = pageQuestion("q", at: 2, macId: "office", agentKey: "codex:remote:session")
        let q3 = pageQuestion("q3", at: 2, agentKey: "codex:remote:other")
        let projection = projectRequestPages([q1, q2, q3, n1, n2, n3]) { _ in false }
        XCTAssertEqual(projection.rows.map(\.members), [[n1, q1], [n2, q2], [n3, q3]])
        XCTAssertEqual(q1.sessionKey?.sessionId, "remote:session")
    }

    func testTwoQuestionsSplitEvenWhenThereAreNoNotesToPlace() {
        let q1 = pageQuestion("q1", at: 1), q2 = pageQuestion("q2", at: 4)
        let n1 = groupNote("n1", at: 2), n2 = groupNote("n2", at: 3)
        let questions = projectRequestPages([q2, q1]) { _ in false }
        XCTAssertEqual(questions.rows.map(\.members), [[q2], [q1]])
        let all = projectRequestPages([q2, n2, n1, q1]) { _ in false }
        XCTAssertEqual(all.rows.map(\.members), [[q2], [n1, n2], [q1]])
        XCTAssertEqual(all.rows[1].representative, n1)
        XCTAssertEqual(all.rows[1].displayed, n2)
    }

    func testStopAndIncompleteIdentityStayStandalone() throws {
        let stop = try hostItem(.stop)
        let next = try hostItem(.whatsNext)
        XCTAssertTrue(try XCTUnwrap(stop.view?.ask).listsTodoQueue)
        XCTAssertTrue(try XCTUnwrap(next.view?.ask).listsTodoQueue)
        XCTAssertTrue(try XCTUnwrap(stop.view?.ask).todoQueue)
        XCTAssertFalse(try XCTUnwrap(next.view?.ask).todoQueue)

        var missing = [
            try hostItem(.askHuman, withIdentity: false),
            pageQuestion("no-kind", at: 2, agentKey: ":remote:session"),
            pageQuestion("no-session", at: 2, agentKey: "codex: ")
        ]
        var noProject = pageQuestion("no-project", at: 2, agentKey: next.view?.agentKey)
        noProject.summary.project.key = ""
        missing.append(noProject)
        let note = groupNote("peer", agentKey: next.view?.agentKey)
        let projection = projectRequestPages([stop, next] + missing + [note]) { _ in false }
        XCTAssertEqual(projection.rowByMemberID[stop.id]?.members, [stop])
        for item in missing { XCTAssertEqual(projection.rowByMemberID[item.id]?.members, [item]) }
        XCTAssertEqual(projection.rowByMemberID[next.id]?.members, [note, next])
    }

    func testPairedHostFixturesRequireFullIdentityForFolding() throws {
        for shape in HostShape.allCases {
            let full = try hostItem(shape)
            let partial = try hostItem(shape, withIdentity: false)
            let peer = groupNote("peer", agentKey: full.view?.agentKey)
            let withIdentity = projectRequestPages([full, peer]) { _ in false }
            let withoutIdentity = projectRequestPages([partial, peer]) { _ in false }
            let folds = shape != .stop && shape != .confirmation
            XCTAssertEqual(withIdentity.rowByMemberID[full.id]?.members, folds ? [peer, full] : [full], shape.rawValue)
            XCTAssertEqual(withoutIdentity.rowByMemberID[partial.id]?.members, [partial], shape.rawValue)
            XCTAssertEqual(full.pageRole, folds ? (shape == .note ? .note : .question) : nil, shape.rawValue)
        }
    }

    func testNativeCodexTakeoverAndFailureCardsFoldBecauseTheWireHasNoOriginBit() throws {
        let formal = try hostItem(.askHuman)
        XCTAssertEqual(formal.view?.ask?.quickReplies, ["Go ahead"])
        for shape in [HostShape.nativeCodex, .takeover, .failure] {
            let item = try hostItem(shape)
            XCTAssertEqual(item.view?.ask?.quickReplies, [])
            XCTAssertEqual(item.view?.ask?.annotatable, false)
            let peer = groupNote("peer", agentKey: item.view?.agentKey)
            XCTAssertEqual(projectRequestPages([item, peer]) { _ in false }.rows.first?.question, item)
        }
    }

    func testAStopWithoutTheExplicitTodoQueueBitLooksLikeAnyOtherAsk() throws {
        let old = try hostItem(.stop, hasTodoQueue: false)
        let peer = groupNote("peer", agentKey: old.view?.agentKey)
        let projection = projectRequestPages([old, peer]) { _ in false }
        XCTAssertEqual(projection.rows.map(\.members), [[peer, old]])
    }

    private enum HostShape: String, CaseIterable {
        case askHuman, whatsNext, stop, failure, nativeCodex, takeover, note, confirmation
    }

    /// Matches ask_view's camelCase payload and omitted false/empty fields. agentKey is supplied at delivery.
    private func hostItem(_ shape: HostShape, withIdentity: Bool = true, hasTodoQueue: Bool = true) throws -> InboxItem {
        let shapeFields: (kind: String, source: String, prompt: String, option: String, selectOnly: Bool, extra: String)
        switch shape {
        case .askHuman: shapeFields = ("codex", "", "Deploy?", "Proceed", false, #","quickReplies":["Go ahead"],"annotatable":true"#)
        case .whatsNext: shapeFields = ("codex", "", "What's next?", "Keep working", false, #","whatsNext":true"#)
        case .stop: shapeFields = ("codex", "", "Continue?", "End", true, hasTodoQueue ? #","todoQueue":true"# : "")
        case .failure: shapeFields = ("codex", "", "The task failed", "Dismiss", true, "")
        case .nativeCodex: shapeFields = ("codex", "Codex App", "Choose an environment", "Staging", false, "")
        case .takeover: shapeFields = ("claude", "", "Which branch?", "Main", false, "")
        case .note: shapeFields = ("codex", "", "", "Received", true, #","async":true,"replyMode":"interject""#)
        case .confirmation: shapeFields = ("claude", "", "", "", false, "")
        }
        let (kind, source, prompt, option, selectOnly, extra) = shapeFields
        let key = "\(kind):remote:session"
        let isConfirm = shape == .confirmation
        let payload = isConfirm ? """
            "confirm":{"title":"Permission","context":[],"detail":{"summary":"Allow this tool?","bodyMd":""},
            "choices":[{"wireIndex":0,"label":"Allow","description":"","role":"primary","recommended":true}],
            "submitLabel":"Confirm","expiresAt":12000}
            """ : """
            "ask":{"isMarkdown":true,"message":{"text":"\(shape == .nativeCodex || shape == .takeover ? "" : "Agent message")","files":[]},
            "questions":[{"text":"\(prompt)","options":[{"text":"\(option)","recommended":false}]}],
            "selectOnly":\(selectOnly),"single":\(shape != .takeover)\(extra)}
            """
        let identity = withIdentity ? #""agentKey":"\#(key)","# : ""
        let json = """
            {"id":"\(shape.rawValue)","kind":"\(isConfirm ? "confirm" : "ask")","createdAt":10,
            "agent":{"kind":"\(kind)","label":"\(kind == "claude" ? "Claude Code" : "Codex")"},"project":{"key":"repo","name":"Project"},
            \(identity)"source":"\(source)","contentHash":"hash",\(payload)}
            """
        let view = try JSONDecoder().decode(RequestView.self, from: Data(json.utf8))
        var item = groupNote(view.id, at: view.createdAt, agentKey: view.agentKey)
        item.view = view
        item.summary.kind = view.kind
        item.summary.project = view.project
        item.summary.agent = view.agent
        return item
    }
}
