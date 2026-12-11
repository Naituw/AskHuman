import XCTest
@testable import AHProtocol

/// Todo collaboration on the wire (docs/specs/todo-collaboration.md): who works on a todo, the thread of notes and
/// questions, the links to todos that messages keep, and `todo.get`. Everything is additive: a Mac and a phone of
/// different ages exchange exactly what each of them knows, and what is not there is not sent.
final class TodoCollabWireTests: XCTestCase {
    private func sample(_ type: String, _ name: String? = nil) throws -> Data {
        let samples = try XCTUnwrap(Fixtures.json("messages.json")["samples"] as? [[String: Any]])
        let found = try XCTUnwrap(
            samples.first { $0["type"] as? String == type && $0["name"] as? String == name }, "no \(type) sample named \(name ?? "-")"
        )
        return try JSONSerialization.data(withJSONObject: XCTUnwrap(found["body"]), options: [.sortedKeys])
    }

    private func decode<M: Decodable>(_ type: M.Type, _ data: Data) throws -> M {
        try AHJSON.decoder.decode(M.self, from: data)
    }

    // MARK: capability

    func testTheMessageRefsBitIsLeftOutWhenFalseAndReadsAsNoWhenMissing() throws {
        let plain = Caps(newTask: true, interject: true, watch: true)
        XCTAssertNil(try AHJSON.tree(plain)["messageRefs"], "what predates it sees what it always saw")
        let on = Caps(newTask: true, interject: true, watch: true, messageRefs: true)
        XCTAssertEqual(try AHJSON.tree(on)["messageRefs"], .bool(true))
        XCTAssertEqual(try AHJSON.value(Caps.self, from: try AHJSON.tree(on)), on)
        let old = try decode(Caps.self, Data(#"{"newTask":true,"interject":true,"watch":true}"#.utf8))
        XCTAssertFalse(old.messageRefs)

        let hello = Hello(nonce: "n", appVer: "1.0", deviceName: "phone")
        XCTAssertNil(try AHJSON.tree(hello)["messageRefs"])
        XCTAssertEqual(try AHJSON.tree(Hello(nonce: "n", appVer: "1.0", deviceName: "p", messageRefs: true))["messageRefs"], .bool(true))
    }

    // MARK: links in messages

    func testARequestKeepsItsRefsAndLeavesThemOutWhenThereAreNone() throws {
        let new = try decode(RequestNew.self, sample("request.new", "todo-refs"))
        let refs = new.request.refs
        XCTAssertEqual(
            refs,
            [
                RefView(id: "t1", state: "claimed", project: "0123456789abcdef"),
                RefView(id: "t9", state: "gone"),
            ]
        )
        XCTAssertEqual(refs[0].kind, "todo")
        XCTAssertTrue(try XCTUnwrap(new.request.ask).message.text.contains("](askhuman://todo/t1)"), "the link stays in the text")

        let plain = try decode(RequestNew.self, sample("request.new", "ask"))
        XCTAssertTrue(plain.request.refs.isEmpty)
        XCTAssertNil(try AHJSON.tree(plain.request)["refs"])
    }

    func testAHistoryExchangeCarriesRefsOnlyWhenAsked() throws {
        let get = try decode(SessionHistoryGet.self, sample("history.session.get", "with-refs"))
        XCTAssertTrue(get.refs)
        XCTAssertNil(try AHJSON.tree(SessionHistoryGet(reqId: "h", agentKey: "k", beforeMs: 1, limit: 8))["refs"])
        let one = try decode(HistoryExchangeGet.self, sample("history.exchange.get", "with-refs"))
        XCTAssertTrue(one.refs)
        XCTAssertNil(try AHJSON.tree(HistoryExchangeGet(reqId: "x", id: "i"))["refs"])

        let page = try decode(SessionHistory.self, sample("history.session", "refs"))
        XCTAssertEqual(page.items[0].refs, [RefView(id: "t1", state: "done", project: "0123456789abcdef")])
        let exchange = try decode(HistoryExchange.self, sample("history.exchange", "refs"))
        XCTAssertEqual(exchange.item?.refs.map(\.state), ["done"])
        XCTAssertNil(try AHJSON.tree(SessionExchange(id: "i", at: 1, channel: "popup", message: "m", qs: []))["refs"])
    }

    // MARK: the list

    func testTheListTellsWhoIsOnATodoAndWhatWaitsForThePerson() throws {
        let list = try decode(ProjectTodos.self, sample("todo.list", "collab"))
        let working = list.pending[0]
        XCTAssertEqual(working.claimedBy, "Cursor")
        XCTAssertTrue(working.waiting)
        XCTAssertEqual(working.thread, 3)
        XCTAssertFalse(working.reminderOnly)
        let reminder = list.pending[1]
        XCTAssertTrue(reminder.reminderOnly)
        XCTAssertNil(reminder.claimedBy)
        XCTAssertEqual(reminder.thread, 0)
        let done = list.history[0]
        XCTAssertEqual(done.doneBy, "Codex")
        XCTAssertEqual(done.thread, 1)

        // A list from an older Mac reads as no one on the todo and nothing written.
        let older = try decode(ProjectTodos.self, sample("todo.list", "full"))
        XCTAssertTrue(older.pending.allSatisfy { $0.claimedBy == nil && !$0.waiting && !$0.reminderOnly && $0.thread == 0 })
        XCTAssertTrue(older.history.allSatisfy { $0.doneBy == nil && $0.thread == 0 })
    }

    func testTheNewWritesCarryTheirFlagAndTheOldOnesDoNot() throws {
        let remind = try decode(TodoOperation.self, sample("todo.op", "remind"))
        XCTAssertEqual(remind.op, "remind")
        XCTAssertEqual(remind.on, true)
        let note = try decode(TodoOperation.self, sample("todo.op", "note"))
        XCTAssertEqual(note.text, "Remember the edge cases")
        XCTAssertNil(note.on)
        XCTAssertNil(try AHJSON.tree(TodoOperation(clientMsgId: "c", id: "p", op: "complete", todoId: "t"))["on"])
    }

    // MARK: one todo

    func testATodoIsAskedForByItsIdAlone() throws {
        let get = try decode(TodoGet.self, sample("todo.get"))
        XCTAssertEqual(get.todoId, "t1")
        XCTAssertEqual(try AHJSON.tree(TodoGet(todoId: "t1")), .object(["todoId": .string("t1")]))
    }

    func testATodoComesWithItsThreadOldestFirst() throws {
        let detail = try decode(TodoDetail.self, sample("todo.detail", "pending"))
        XCTAssertTrue(detail.found)
        XCTAssertEqual(detail.state, "waiting")
        XCTAssertEqual(detail.project, TodoDetailProject(id: "0123456789abcdef", name: "app"))
        XCTAssertEqual(detail.claimedBy, "Cursor")
        XCTAssertEqual(detail.claimUntilMs, 1_792_907_200_000)
        XCTAssertEqual(detail.att, 2)
        XCTAssertEqual(detail.threadTotal, 3)
        XCTAssertEqual(detail.thread.map(\.kind), ["note", "question", "question"])

        let note = detail.thread[0]
        XCTAssertTrue(note.human)
        XCTAssertEqual(note.files, [TodoThreadFile(name: "notes.txt", size: 120)])
        let open = detail.thread[1]
        XCTAssertFalse(open.human)
        XCTAssertEqual(open.by, "Cursor")
        XCTAssertEqual(open.options, [TodoThreadOption(text: "JSON", recommended: true), TodoThreadOption(text: "YAML")])
        XCTAssertNil(open.answer)
        let answered = detail.thread[2]
        XCTAssertEqual(
            answered.answer, TodoThreadAnswer(atMs: 1_792_900_400_000, human: true, selected: ["No"], text: "keep it short")
        )
    }

    func testAFinishedTodoAndAMissingOneAreAnswersToo() throws {
        let done = try decode(TodoDetail.self, sample("todo.detail", "done"))
        XCTAssertEqual(done.state, "done")
        XCTAssertEqual(done.doneBy, "Codex")
        XCTAssertEqual(done.doneAtMs, 1_792_800_900_000)
        XCTAssertTrue(done.thread.isEmpty)
        XCTAssertNil(done.claimedBy)

        let gone = try decode(TodoDetail.self, sample("todo.detail", "missing"))
        XCTAssertFalse(gone.found)
        XCTAssertEqual(gone.state, "gone")
        XCTAssertNil(gone.project)
    }

    func testTheNewMessagesAreRegisteredAndTheLimitIsTheMacs() {
        let types = MessageRegistry.all.map { $0.type }
        XCTAssertTrue(types.contains(TodoGet.type))
        XCTAssertTrue(types.contains(TodoDetail.type))
        // `MAX_MESSAGE_REFS` in `src-tauri/src/ios/wire.rs`.
        XCTAssertEqual(Wire.maxMessageRefs, 32)
    }
}
